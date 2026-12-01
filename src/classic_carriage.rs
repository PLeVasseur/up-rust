//! One classic message boundary for the primary typed roles.
use crate::{
    OwnedAttachment, PayloadIdentity, UCode, UListener, UMessage, UOwnedFrame, UOwnedListener,
    UOwnedTransportImpl, UStatus, UTransport, UUri, UWireError,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Payload-agnostic classic `.proto` carriage. Native-token projection always
/// refuses; this adapter is never a native loan capability. Scoped reception
/// requires the underlying binding's real synchronous-release attachment hook.
///
/// A received Publish message that carries the routing sink that
/// [`PublishValidator`](crate::PublishValidator) accepts is projected to an owned
/// frame that keeps the sink. An omitted sink filter matches only a message without
/// a sink, so only a listener whose sink filter matches the routing sink receives
/// it. A matching message that cannot be projected to an owned frame is not
/// delivered to the listener and is counted in [`Self::stats`]; a receive call that
/// gets one returns an `InvalidArgument` error instead.
pub struct ClassicCarriage<T: UTransport + ?Sized> {
    transport: Arc<T>,
    stats: Arc<ClassicCarriageStats>,
}
impl<T: UTransport + ?Sized> std::fmt::Debug for ClassicCarriage<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClassicCarriage").finish_non_exhaustive()
    }
}
impl<T: UTransport + ?Sized> ClassicCarriage<T> {
    /// Uses an existing classic binding; no serializer or negotiation is added.
    pub fn new(transport: Arc<T>) -> Self {
        Self {
            transport,
            stats: Arc::default(),
        }
    }

    /// Counts of received messages that this carriage's listeners rejected.
    #[must_use]
    pub fn stats(&self) -> &ClassicCarriageStats {
        &self.stats
    }
}

/// Received messages that the listeners of one [`ClassicCarriage`] rejected.
///
/// A listener has no error return. A received message that matches a listener's
/// filters but cannot be projected to an owned frame does not reach that listener;
/// it is counted here instead, once for each listener it was delivered to. A pull
/// receive returns the same projection error to its caller and is not counted.
///
/// The counter is reached only by a delivered message that the projection to
/// native frame metadata refuses although it is a [`UMessage`]. Message validation
/// and native frame metadata both accept the Publish routing sink, so a message
/// carrying it does not reach this counter. The counter aggregates every listener
/// of this carriage; the listener's filters appear only in the accompanying
/// warning.
#[derive(Debug, Default)]
pub struct ClassicCarriageStats {
    /// Matching messages that could not be projected to an owned frame. The
    /// listener was not called for them.
    pub rejected: AtomicU64,
}

fn project(message: UMessage) -> Result<UOwnedFrame, UStatus> {
    let metadata = crate::frame::metadata::try_project_umessage_to_frame_metadata(&message)
        .map_err(|e| UStatus::fail_with_code(UCode::InvalidArgument, e.to_string()))?;
    // Option<Bytes> retains absent versus present-empty and shares owned bytes.
    UOwnedFrame::new(metadata, message.payload())
        .map_err(|e| UStatus::fail_with_code(UCode::InvalidArgument, e.to_string()))
}
struct Listener {
    source: UUri,
    sink: Option<UUri>,
    inner: Arc<dyn UOwnedListener>,
    stats: Arc<ClassicCarriageStats>,
}
impl Listener {
    async fn deliver(&self, projected: Result<UOwnedFrame, UStatus>) {
        match projected {
            Ok(frame) => self.inner.on_receive_owned(frame).await,
            Err(status) => {
                self.stats.rejected.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    source_filter = %self.source,
                    sink_filter = ?self.sink,
                    ?status,
                    "classic carriage rejected a received message it could not project to a frame"
                );
            }
        }
    }
}
#[async_trait::async_trait]
impl UListener for Listener {
    async fn on_receive(&self, message: UMessage) {
        if !self.source.matches(message.source())
            || match (&self.sink, message.sink()) {
                (None, None) => false,
                (Some(filter), Some(actual)) => !filter.matches(actual),
                _ => true,
            }
        {
            return;
        }
        self.deliver(project(message)).await;
    }
}
#[async_trait::async_trait]
impl<T: UTransport + ?Sized> UOwnedTransportImpl for ClassicCarriage<T> {
    fn admit_payload_contract(
        &self,
        identity: PayloadIdentity,
        _family: Option<crate::wire::WireIdentity>,
    ) -> Result<(), UWireError> {
        if matches!(identity, PayloadIdentity::Fixed(_)) {
            Ok(())
        } else {
            Err(UWireError::invalid_payload(
                "classic carriage refuses native identity",
            ))
        }
    }
    async fn send_validated_owned(&self, frame: UOwnedFrame) -> Result<(), UStatus> {
        let (metadata, payload) = frame.into_parts();
        let message = crate::frame::metadata::try_project_frame_to_umessage(metadata, payload)
            .map_err(|e| UStatus::fail_with_code(UCode::InvalidArgument, e.to_string()))?;
        self.transport.send(message).await
    }
    async fn receive_validated_owned(
        &self,
        source: &UUri,
        sink: Option<&UUri>,
    ) -> Result<UOwnedFrame, UStatus> {
        loop {
            let frame = project(self.transport.receive(source, sink).await?)?;
            if source.matches(frame.metadata().source())
                && match (sink, frame.metadata().sink()) {
                    (None, None) => true,
                    (Some(filter), Some(actual)) => filter.matches(actual),
                    _ => false,
                }
            {
                return Ok(frame);
            }
        }
    }
    async fn attach_validated_owned_listener(
        &self,
        source: &UUri,
        sink: Option<&UUri>,
        listener: Arc<dyn UOwnedListener>,
    ) -> Result<OwnedAttachment, UStatus> {
        let wrapped = Arc::new(Listener {
            source: source.clone(),
            sink: sink.cloned(),
            inner: listener,
            stats: Arc::clone(&self.stats),
        });
        // The returned physical handle owns this exact wrapper. No per-message
        // listener map or pointer reconstruction; cancellation is binding-owned.
        self.transport.attach_listener(source, sink, wrapped).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;
    use crate::{PayloadEncoding, UMessageBuilder};
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingOwnedListener {
        sinks: Mutex<Vec<Option<UUri>>>,
    }

    impl RecordingOwnedListener {
        fn sinks(&self) -> Vec<Option<UUri>> {
            self.sinks.lock().expect("sinks lock poisoned").clone()
        }
    }

    #[async_trait::async_trait]
    impl UOwnedListener for RecordingOwnedListener {
        async fn on_receive_owned(&self, frame: UOwnedFrame) {
            self.sinks
                .lock()
                .expect("sinks lock poisoned")
                .push(frame.metadata().sink().cloned());
        }
    }

    fn topic() -> UUri {
        UUri::try_from_parts("vehicle", 0x0001_4210, 0x01, 0x9000).expect("failed to create topic")
    }

    fn routing_sink() -> UUri {
        UUri::try_from_parts("vcu.othervin", 0xFFFF_FFFF, 0xFF, 0xFFFF)
            .expect("failed to create routing sink URI")
    }

    fn publish_with_routing_sink() -> UMessage {
        let attributes = crate::UAttributes {
            commstatus: None,
            id: crate::UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority: None,
            reqid: None,
            sink: Some(routing_sink()),
            source: topic(),
            token: None,
            traceparent: None,
            ttl: None,
            type_: crate::UMessageType::Publish,
        };
        UMessage::new(attributes, None).expect("publish message with routing sink")
    }

    fn listener(
        source: UUri,
        sink: Option<UUri>,
        inner: Arc<RecordingOwnedListener>,
        stats: Arc<ClassicCarriageStats>,
    ) -> Listener {
        Listener {
            source,
            sink,
            inner,
            stats,
        }
    }

    // Purpose: a rejected projection reaches the carriage's counter once and does
    // not reach the inner listener.
    // Oracle: `rejected` is 1 and the inner listener recorded no frame.
    // Not established: which received message the projection rejects; the
    // rejection is supplied directly. Message validation and native frame
    // metadata both accept the Publish routing sink, so it is not such a message.
    #[tokio::test]
    async fn rejected_projection_is_counted_once_and_not_delivered() {
        let inner = Arc::new(RecordingOwnedListener::default());
        let stats = Arc::new(ClassicCarriageStats::default());
        let listener = listener(topic(), None, inner.clone(), stats.clone());
        listener
            .deliver(Err(UStatus::fail_with_code(
                UCode::InvalidArgument,
                "payload bytes require a payload encoding",
            )))
            .await;
        assert_eq!(stats.rejected.load(Ordering::Relaxed), 1);
        assert!(inner.sinks().is_empty());
    }

    // Purpose: a delivered message and a message outside the listener's filters
    // are not counted as rejections.
    // Oracle: the inner listener recorded one frame and `rejected` stays 0.
    #[tokio::test]
    async fn delivered_and_filtered_messages_are_not_counted() {
        let inner = Arc::new(RecordingOwnedListener::default());
        let stats = Arc::new(ClassicCarriageStats::default());
        let listener = listener(topic(), None, inner.clone(), stats.clone());
        let delivered = UMessageBuilder::publish(topic())
            .build_with_payload("event", PayloadEncoding::TEXT)
            .expect("publish message");
        let other_topic = UUri::try_from_parts("vehicle", 0x0001_4210, 0x01, 0x9001)
            .expect("failed to create topic");
        let filtered = UMessageBuilder::publish(other_topic)
            .build()
            .expect("publish message");
        listener.on_receive(delivered).await;
        listener.on_receive(filtered).await;
        assert_eq!(inner.sinks(), vec![None]);
        assert_eq!(stats.rejected.load(Ordering::Relaxed), 0);
    }

    // Purpose: a listener registered without a sink filter does not receive a
    // Publish that carries a routing sink, and that non-match is not a rejection.
    // Oracle: the inner listener records no frame and `rejected` stays 0.
    #[tokio::test]
    async fn listener_without_sink_filter_skips_routing_sink() {
        let inner = Arc::new(RecordingOwnedListener::default());
        let stats = Arc::new(ClassicCarriageStats::default());
        let listener = listener(topic(), None, inner.clone(), stats.clone());
        listener.on_receive(publish_with_routing_sink()).await;
        assert!(inner.sinks().is_empty());
        assert_eq!(stats.rejected.load(Ordering::Relaxed), 0);
    }

    // Purpose: a listener whose sink filter matches the routing sink receives the
    // Publish as a frame that keeps the sink.
    // Oracle: the inner listener records exactly one frame, whose sink is the
    // routing sink, and `rejected` stays 0.
    // Not established: registration. The wildcard source and sink filter pair is
    // set directly on the wrapper; registration validation is not exercised, and
    // this is not a subscriber delivery route.
    #[tokio::test]
    async fn listener_with_matching_sink_filter_receives_routing_sink() {
        let inner = Arc::new(RecordingOwnedListener::default());
        let stats = Arc::new(ClassicCarriageStats::default());
        let listener = listener(UUri::any(), Some(UUri::any()), inner.clone(), stats.clone());
        listener.on_receive(publish_with_routing_sink()).await;
        assert_eq!(inner.sinks(), vec![Some(routing_sink())]);
        assert_eq!(stats.rejected.load(Ordering::Relaxed), 0);
    }

    // Purpose: ClassicCarriage<LocalTransport>::send_owned propagates LocalTransport's
    // Publish routing-sink refusal to its caller without also counting it as an
    // asynchronous listener conversion rejection.
    // Oracle: exact UCode::Unimplemented and message, 0 callbacks on an attached
    // matching owned listener, and `stats().rejected == 0`.
    #[cfg(feature = "util")]
    #[tokio::test]
    async fn send_owned_propagates_local_transport_routing_sink_refusal_without_counting_rejected()
    {
        let carriage =
            ClassicCarriage::new(Arc::new(crate::local_transport::LocalTransport::default()));
        let inner = Arc::new(RecordingOwnedListener::default());
        let _attachment = carriage
            .attach_validated_owned_listener(&UUri::any(), Some(&UUri::any()), inner.clone())
            .await
            .expect("attach matching owned listener");

        let frame =
            project(publish_with_routing_sink()).expect("publish with routing sink projects");
        assert_eq!(frame.metadata().sink(), Some(&routing_sink()));

        let error = crate::UOwnedTransport::send_owned(&carriage, frame)
            .await
            .unwrap_err();
        assert_eq!(error.code(), UCode::Unimplemented);
        assert_eq!(
            error.message(),
            Some("LocalTransport does not support a Publish routing sink")
        );
        assert!(inner.sinks().is_empty());
        assert_eq!(carriage.stats().rejected.load(Ordering::Relaxed), 0);
    }
}
