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
}
