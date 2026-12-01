/********************************************************************************
 * Copyright (c) 2024 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

/*!
Provides an implementation of uProtocol's [Transport & Session Layer API](crate::UTransport) which can be used for connecting uEntities that are running in the same process.

`LocalTransport` is an in-process fan-out with no authority-to-remote-endpoint routing contract. [`UTransport::send`] refuses any Publish message carrying a sink with [`UCode::Unimplemented`] (`"LocalTransport does not support a Publish routing sink"`) before dispatch, even when a registered listener's sink filter would match, while preserving Publish messages without a sink and all other message kinds and listener filters.
*/

use std::{collections::HashSet, sync::Arc};

use std::sync::RwLock;

use crate::{
    verify_filter_criteria, ComparableListener, UCode, UListener, UMessage, UMessageType, UStatus,
    UTransport, UUri,
};

#[derive(Clone, Eq, PartialEq, Hash)]
struct RegisteredListener {
    source_filter: UUri,
    sink_filter: Option<UUri>,
    listener: ComparableListener,
}

impl RegisteredListener {
    fn matches(&self, source: &UUri, sink: Option<&UUri>) -> bool {
        if !self.source_filter.matches(source) {
            return false;
        }

        if let Some(pattern) = &self.sink_filter {
            sink.is_some_and(|candidate_sink| pattern.matches(candidate_sink))
        } else {
            sink.is_none()
        }
    }
    fn matches_msg(&self, msg: &UMessage) -> bool {
        self.matches(msg.source(), msg.sink())
    }
    async fn on_receive(&self, msg: UMessage) {
        self.listener.on_receive(msg).await
    }
}

/// A [`UTransport`] that can be used to exchange messages within a single process.
///
/// `LocalTransport` is an in-process fan-out with no authority-to-remote-endpoint routing
/// contract. A message sent via [`UTransport::send`] is dispatched to all registered listeners
/// that match the message's source and sink filters on the current thread, except that any
/// Publish message with a present sink is refused before dispatch with [`UCode::Unimplemented`]
/// (`"LocalTransport does not support a Publish routing sink"`), even if a registered listener's
/// sink filter would match. Ordinary Publish messages without a sink and all `Request`,
/// `Response`, and `Notification` messages and listener filters remain supported.
#[derive(Default)]
pub struct LocalTransport {
    listeners: Arc<RwLock<HashSet<RegisteredListener>>>,
}

impl core::fmt::Debug for LocalTransport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LocalTransport").finish_non_exhaustive()
    }
}

impl LocalTransport {
    async fn dispatch(&self, message: UMessage) {
        let listeners: Vec<_> = self
            .listeners
            .read()
            .expect("listener registry")
            .iter()
            .filter(|entry| entry.matches_msg(&message))
            .cloned()
            .collect();
        for listener in listeners {
            listener.on_receive(message.clone()).await;
        }
    }
}

#[async_trait::async_trait]
impl UTransport for LocalTransport {
    /// Dispatches `message` to all matching in-process listeners on the current thread.
    ///
    /// # Errors
    ///
    /// Returns [`UCode::Unimplemented`] with `"LocalTransport does not support a Publish routing sink"`
    /// before dispatch if `message` is a [`UMessageType::Publish`] carrying any sink, even when a
    /// registered listener's sink filter would match.
    async fn send(&self, message: UMessage) -> Result<(), UStatus> {
        if message.type_() == UMessageType::Publish && message.sink().is_some() {
            return Err(UStatus::fail_with_code(
                UCode::Unimplemented,
                "LocalTransport does not support a Publish routing sink",
            ));
        }
        self.dispatch(message).await;
        Ok(())
    }

    async fn register_listener(
        &self,
        source_filter: &UUri,
        sink_filter: Option<&UUri>,
        listener: Arc<dyn UListener>,
    ) -> Result<(), UStatus> {
        verify_filter_criteria(source_filter, sink_filter).map_err(|status| *status)?;
        let registered_listener = RegisteredListener {
            source_filter: source_filter.to_owned(),
            sink_filter: sink_filter.map(|u| u.to_owned()),
            listener: ComparableListener::new(listener),
        };
        let mut listeners = self.listeners.write().expect("listener registry");
        listeners.insert(registered_listener);
        Ok(())
    }

    #[cfg(feature = "owned-frame-transport")]
    async fn attach_listener(
        &self,
        source: &UUri,
        sink: Option<&UUri>,
        listener: Arc<dyn UListener>,
    ) -> Result<crate::OwnedAttachment, UStatus> {
        verify_filter_criteria(source, sink).map_err(|e| *e)?;
        let entry = RegisteredListener {
            source_filter: source.clone(),
            sink_filter: sink.cloned(),
            listener: ComparableListener::new(listener),
        };
        let exact = entry.clone();
        let registry = self.listeners.clone();
        let mut entries = self.listeners.write().expect("listener registry");
        if entries.contains(&entry) {
            return Err(UStatus::fail_with_code(
                crate::UCode::AlreadyExists,
                "listener already registered for filters",
            ));
        }
        let handle = crate::OwnedAttachment::new(move || {
            registry.write().expect("listener registry").remove(&exact);
            Ok(())
        });
        entries.insert(entry);
        Ok(handle)
    }

    async fn unregister_listener(
        &self,
        source_filter: &UUri,
        sink_filter: Option<&UUri>,
        listener: Arc<dyn UListener>,
    ) -> Result<(), UStatus> {
        verify_filter_criteria(source_filter, sink_filter).map_err(|status| *status)?;
        let registered_listener = RegisteredListener {
            source_filter: source_filter.to_owned(),
            sink_filter: sink_filter.map(|u| u.to_owned()),
            listener: ComparableListener::new(listener),
        };
        let mut listeners = self.listeners.write().expect("listener registry");
        if listeners.remove(&registered_listener) {
            Ok(())
        } else {
            Err(UStatus::fail_with_code(
                crate::UCode::NotFound,
                "no such listener registered for filters",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        utransport::MockUListener, LocalUriProvider, StaticUriProvider, UCode, UMessageBuilder,
    };

    #[tokio::test]
    async fn test_send_dispatches_to_matching_listener() {
        const RESOURCE_ID: u16 = 0xa1b3;
        let mut listener = MockUListener::new();
        listener.expect_on_receive().once().return_const(());
        let listener_ref = Arc::new(listener);
        let uri_provider = StaticUriProvider::new("my-vehicle", 0x0001_100D, 0x02)
            .expect("failed to create URI provider");
        let transport = LocalTransport::default();

        transport
            .register_listener(
                &uri_provider.get_resource_uri(RESOURCE_ID),
                None,
                listener_ref.clone(),
            )
            .await
            .unwrap();
        let _ = transport
            .send(
                UMessageBuilder::publish(uri_provider.get_resource_uri(RESOURCE_ID))
                    .build()
                    .unwrap(),
            )
            .await;

        transport
            .unregister_listener(
                &uri_provider.get_resource_uri(RESOURCE_ID),
                None,
                listener_ref,
            )
            .await
            .unwrap();
        let _ = transport
            .send(
                UMessageBuilder::publish(uri_provider.get_resource_uri(RESOURCE_ID))
                    .build()
                    .unwrap(),
            )
            .await;
    }

    #[tokio::test]
    async fn test_send_does_not_dispatch_to_non_matching_listener() {
        const RESOURCE_ID: u16 = 0xa1b3;
        let mut listener = MockUListener::new();
        listener.expect_on_receive().never().return_const(());
        let listener_ref = Arc::new(listener);
        let uri_provider = StaticUriProvider::new("my-vehicle", 0x0001_100D, 0x02)
            .expect("failed to create URI provider");
        let transport = LocalTransport::default();

        transport
            .register_listener(
                &uri_provider.get_resource_uri(RESOURCE_ID + 10),
                None,
                listener_ref.clone(),
            )
            .await
            .unwrap();
        let _ = transport
            .send(
                UMessageBuilder::publish(uri_provider.get_resource_uri(RESOURCE_ID))
                    .build()
                    .unwrap(),
            )
            .await;

        transport
            .unregister_listener(
                &uri_provider.get_resource_uri(RESOURCE_ID + 10),
                None,
                listener_ref,
            )
            .await
            .unwrap();
        let _ = transport
            .send(
                UMessageBuilder::publish(uri_provider.get_resource_uri(RESOURCE_ID))
                    .build()
                    .unwrap(),
            )
            .await;
    }

    #[tokio::test]
    async fn test_register_listener_is_idempotent() {
        const RESOURCE_ID: u16 = 0xa1b3;
        let mut listener = MockUListener::new();
        listener.expect_on_receive().once().return_const(());
        let listener_ref = Arc::new(listener);
        let uri_provider = StaticUriProvider::new("my-vehicle", 0x0001_100D, 0x02)
            .expect("failed to create URI provider");
        let topic = uri_provider.get_resource_uri(RESOURCE_ID);
        let transport = LocalTransport::default();

        transport
            .register_listener(&topic, None, listener_ref.clone())
            .await
            .unwrap();
        transport
            .register_listener(&topic, None, listener_ref.clone())
            .await
            .unwrap();

        transport
            .send(UMessageBuilder::publish(topic.clone()).build().unwrap())
            .await
            .unwrap();
        transport
            .unregister_listener(&topic, None, listener_ref)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn test_register_listener_rejects_invalid_filters() {
        let listener = Arc::new(MockUListener::new());
        let uri_provider = StaticUriProvider::new("my-vehicle", 0x0001_100D, 0x02)
            .expect("failed to create URI provider");
        let invalid_source_filter = uri_provider.get_resource_uri(0x0001);
        let transport = LocalTransport::default();

        let error = transport
            .register_listener(&invalid_source_filter, None, listener)
            .await
            .unwrap_err();

        assert_eq!(error.code(), UCode::InvalidArgument);
    }

    #[tokio::test]
    async fn test_unregister_listener_rejects_invalid_filters() {
        let listener = Arc::new(MockUListener::new());
        let uri_provider = StaticUriProvider::new("my-vehicle", 0x0001_100D, 0x02)
            .expect("failed to create URI provider");
        let invalid_source_filter = uri_provider.get_resource_uri(0x0001);
        let transport = LocalTransport::default();

        let error = transport
            .unregister_listener(&invalid_source_filter, None, listener)
            .await
            .unwrap_err();

        assert_eq!(error.code(), UCode::InvalidArgument);
    }

    mod publish_routing_sink_refusal {
        use super::*;
        use crate::prelude::*;
        use crate::{UAttributes, UUID};

        const EXPECTED_REFUSAL_MESSAGE: &str =
            "LocalTransport does not support a Publish routing sink";

        fn topic() -> UUri {
            UUri::try_from_parts("my-vehicle", 0x0001_100D, 0x02, 0xa1b3).unwrap()
        }

        fn routing_sink(authority: &str) -> UUri {
            UUri::try_from_parts(authority, 0xFFFF_FFFF, 0xFF, 0xFFFF).unwrap()
        }

        fn publish_with_routing_sink(authority: &str) -> UMessage {
            let attributes = UAttributes {
                commstatus: None,
                id: UUID::build(),
                payload_encoding_id: None,
                permission_level: None,
                priority: None,
                reqid: None,
                sink: Some(routing_sink(authority)),
                source: topic(),
                token: None,
                traceparent: None,
                ttl: None,
                type_: UMessageType::Publish,
            };
            UMessage::new(attributes, None).expect("valid publish message with routing sink")
        }

        fn assert_unimplemented_routing_sink(error: UStatus) {
            assert_eq!(error.code(), UCode::Unimplemented);
            assert_eq!(error.message(), Some(EXPECTED_REFUSAL_MESSAGE));
        }

        // Purpose: LocalTransport refuses a Publish carrying a routing sink
        // before dispatch even when registered listeners match the sink.
        // Oracle: exact UCode::Unimplemented and message, and 0 callbacks on
        // both exact-sink and wildcard-sink matching listeners.
        // Not established: behavior of any non-local or consuming binding.
        #[tokio::test]
        async fn refuses_publish_with_routing_sink_without_invoking_matching_listeners() {
            let transport = LocalTransport::default();
            let sink = routing_sink("vcu.othervin");

            let mut exact_sink_listener = MockUListener::new();
            exact_sink_listener.expect_on_receive().times(0);
            transport
                .register_listener(&topic(), Some(&sink), Arc::new(exact_sink_listener))
                .await
                .unwrap();

            let mut wildcard_sink_listener = MockUListener::new();
            wildcard_sink_listener.expect_on_receive().times(0);
            transport
                .register_listener(
                    &UUri::any(),
                    Some(&UUri::any()),
                    Arc::new(wildcard_sink_listener),
                )
                .await
                .unwrap();

            let error = transport
                .send(publish_with_routing_sink("vcu.othervin"))
                .await
                .unwrap_err();
            assert_unimplemented_routing_sink(error);
        }

        // Purpose: LocalTransport returns the same refusal when no listener
        // matches the Publish routing sink (empty registry or omitted sink filter).
        // Oracle: exact UCode::Unimplemented and message in both cases, and 0
        // callbacks on an omitted-sink listener.
        #[tokio::test]
        async fn refuses_publish_with_routing_sink_without_matching_listener() {
            let transport = LocalTransport::default();

            let error_no_listeners = transport
                .send(publish_with_routing_sink("vcu.othervin"))
                .await
                .unwrap_err();
            assert_unimplemented_routing_sink(error_no_listeners);

            let mut omitted_sink_listener = MockUListener::new();
            omitted_sink_listener.expect_on_receive().times(0);
            transport
                .register_listener(&topic(), None, Arc::new(omitted_sink_listener))
                .await
                .unwrap();

            let error_omitted_sink = transport
                .send(publish_with_routing_sink("vcu.othervin"))
                .await
                .unwrap_err();
            assert_unimplemented_routing_sink(error_omitted_sink);
        }

        // Purpose: ordinary Publish without a sink continues to deliver to a
        // matching omitted-sink listener and returns Ok(()).
        // Oracle: send returns Ok(()) and the listener receives exactly 1 callback.
        #[tokio::test]
        async fn delivers_ordinary_publish_without_sink() {
            let transport = LocalTransport::default();
            let mut listener = MockUListener::new();
            listener.expect_on_receive().once().return_const(());

            transport
                .register_listener(&topic(), None, Arc::new(listener))
                .await
                .unwrap();

            let result = transport
                .send(UMessageBuilder::publish(topic()).build().unwrap())
                .await;
            assert!(result.is_ok());
        }

        // Purpose: Request, Response, and Notification delivery and sink-filter
        // matching remain unaffected by the Publish routing-sink refusal.
        // Oracle: each kind returns Ok(()), invokes its matching sink-filter
        // listener exactly once, and invokes mismatched-sink and omitted-sink
        // listeners 0 times.
        #[tokio::test]
        async fn preserves_request_response_and_notification_filtering() {
            let transport = LocalTransport::default();

            let mut omitted_sink_wildcard = MockUListener::new();
            omitted_sink_wildcard.expect_on_receive().times(0);
            transport
                .register_listener(&UUri::any(), None, Arc::new(omitted_sink_wildcard))
                .await
                .unwrap();

            // Notification
            let notify_dest = UUri::try_from_parts("my-vehicle", 0x0001_2000, 1, 0x0000).unwrap();
            let other_dest = UUri::try_from_parts("my-vehicle", 0x0001_2001, 1, 0x0000).unwrap();
            let mut notify_match = MockUListener::new();
            notify_match.expect_on_receive().once().return_const(());
            let mut notify_mismatch = MockUListener::new();
            notify_mismatch.expect_on_receive().times(0);
            transport
                .register_listener(&topic(), Some(&notify_dest), Arc::new(notify_match))
                .await
                .unwrap();
            transport
                .register_listener(&topic(), Some(&other_dest), Arc::new(notify_mismatch))
                .await
                .unwrap();
            let notification = UMessageBuilder::notification(topic(), notify_dest.clone())
                .build()
                .unwrap();
            assert!(transport.send(notification).await.is_ok());

            // Request
            let method = UUri::try_from_parts("my-vehicle", 0x0001_3000, 1, 0x1000).unwrap();
            let other_method = UUri::try_from_parts("my-vehicle", 0x0001_3000, 1, 0x1001).unwrap();
            let reply_to = UUri::try_from_parts("my-vehicle", 0x0001_4000, 1, 0x0000).unwrap();
            let other_reply_to =
                UUri::try_from_parts("my-vehicle", 0x0001_4001, 1, 0x0000).unwrap();

            let mut req_match = MockUListener::new();
            req_match.expect_on_receive().once().return_const(());
            let mut req_mismatch = MockUListener::new();
            req_mismatch.expect_on_receive().times(0);
            transport
                .register_listener(&reply_to, Some(&method), Arc::new(req_match))
                .await
                .unwrap();
            transport
                .register_listener(&reply_to, Some(&other_method), Arc::new(req_mismatch))
                .await
                .unwrap();
            let request = UMessageBuilder::request(method.clone(), reply_to.clone(), 5_000)
                .build()
                .unwrap();
            assert!(transport.send(request.clone()).await.is_ok());

            // Response
            let mut resp_match = MockUListener::new();
            resp_match.expect_on_receive().once().return_const(());
            let mut resp_mismatch = MockUListener::new();
            resp_mismatch.expect_on_receive().times(0);
            transport
                .register_listener(&method, Some(&reply_to), Arc::new(resp_match))
                .await
                .unwrap();
            transport
                .register_listener(&method, Some(&other_reply_to), Arc::new(resp_mismatch))
                .await
                .unwrap();
            let response = UMessageBuilder::response_for_request(request.attributes())
                .build()
                .unwrap();
            assert!(transport.send(response).await.is_ok());
        }

        // Purpose: end-to-end check that a Publish message given a routing sink
        // via UMessage::with_publish_routing_sink is refused by LocalTransport.
        // Oracle: exact UCode::Unimplemented and message, and 0 callbacks on a
        // matching sink-filter listener.
        #[cfg(feature = "dispatcher-api")]
        #[tokio::test]
        async fn refuses_publish_routed_via_dispatcher_api() {
            let transport = LocalTransport::default();
            let sink = routing_sink("vcu.othervin");

            let mut matching_listener = MockUListener::new();
            matching_listener.expect_on_receive().times(0);
            transport
                .register_listener(&topic(), Some(&sink), Arc::new(matching_listener))
                .await
                .unwrap();

            let routed = UMessageBuilder::publish(topic())
                .build()
                .unwrap()
                .with_publish_routing_sink("vcu.othervin")
                .unwrap();
            let error = transport.send(routed).await.unwrap_err();
            assert_unimplemented_routing_sink(error);
        }
    }
}
