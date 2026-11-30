/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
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

//! Owned native-frame communication-layer facade.
//!
//! This module is additive to the existing `communication` API. It builds L2
//! roles on top of [`UOwnedTransport`](crate::UOwnedTransport) without changing [`crate::UTransport`]
//! or the existing `communication::{Publisher, Subscriber, Notifier, RpcClient,
//! RpcServer}` traits. The owned receive/listener roles convert owned native
//! frames back to `UMessage` before invoking ordinary [`crate::UListener`]
//! handlers, so callers do not need to name transport core, loan, or metadata
//! codec types.

use crate::prelude::*;
use std::collections::{hash_map::Entry, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use async_trait::async_trait;

use crate::{
    communication::{
        CallOptions, NotificationError, PubSubError, RegistrationError, ServiceInvocationError,
        SubscriptionChangeHandler, SubscriptionStatus, UPayload,
    },
    LocalUriProvider, UCode, UListener, UMessage, UMessageBuilder, UOwnedFrame, UOwnedListener,
    UOwnedTransport, UStatus, UUri, UUID,
};

pub use crate::communication::RequestHandler;

fn build_message_with_payload<S: crate::umessage::BuilderState>(
    builder: &mut UMessageBuilder<S>,
    payload: Option<UPayload>,
) -> Result<UMessage, crate::UMessageError> {
    match payload {
        Some(payload) => {
            builder.build_with_payload(payload.payload().clone(), payload.payload_encoding())
        }
        None => builder.build(),
    }
}

fn frame_from_message(message: &UMessage) -> Result<UOwnedFrame, crate::UFrameMetadataError> {
    let metadata = crate::frame::metadata::try_project_umessage_to_frame_metadata(message)?;
    UOwnedFrame::new(metadata, message.payload())
}

fn message_from_frame(frame: UOwnedFrame) -> Result<UMessage, crate::UFrameMetadataError> {
    crate::frame::metadata::try_project_frame_to_umessage(
        frame.metadata().clone(),
        frame.payload().cloned(),
    )
}

fn listener_pointer(listener: &Arc<dyn UListener>) -> usize {
    let ptr = Arc::as_ptr(listener);
    let thin_ptr = ptr as *const ();
    thin_ptr as usize
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct MessageListenerKey {
    source_filter: UUri,
    sink_filter: Option<UUri>,
    listener: usize,
}

impl MessageListenerKey {
    fn new(
        source_filter: &UUri,
        sink_filter: Option<&UUri>,
        listener: &Arc<dyn UListener>,
    ) -> Self {
        Self {
            source_filter: source_filter.clone(),
            sink_filter: sink_filter.cloned(),
            listener: listener_pointer(listener),
        }
    }
}

/// Received frames that the handlers of one owned [`Subscriber`] or [`Notifier`]
/// did not get.
///
/// A listener has no error return. A delivered frame whose metadata cannot be
/// projected to a [`UMessage`] does not reach the handler; it is counted here
/// instead, once for each registered handler it was delivered to.
///
/// The counter aggregates every registration of one role value. The source and
/// sink filters of the registration appear only in the accompanying warning.
#[derive(Debug, Default)]
pub struct ListenerStats {
    /// Delivered frames that could not be projected to a message. The handler
    /// was not called for them.
    pub rejected: AtomicU64,
}

struct MessageListener {
    inner: Arc<dyn UListener>,
    stats: Arc<ListenerStats>,
    source_filter: UUri,
    sink_filter: Option<UUri>,
}

#[async_trait]
impl UOwnedListener for MessageListener {
    async fn on_receive_owned(&self, frame: UOwnedFrame) {
        match message_from_frame(frame) {
            Ok(message) => self.inner.on_receive(message).await,
            Err(error) => {
                self.stats.rejected.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    %error,
                    source_filter = %self.source_filter,
                    sink_filter = ?self.sink_filter,
                    "owned listener rejected a frame it could not project to a message"
                );
            }
        }
    }
}

type MessageListenerMap = tokio::sync::Mutex<HashMap<MessageListenerKey, Arc<dyn UOwnedListener>>>;

async fn register_message_listener<T>(
    transport: &T,
    listeners: &MessageListenerMap,
    stats: &Arc<ListenerStats>,
    source_filter: &UUri,
    sink_filter: Option<&UUri>,
    listener: Arc<dyn UListener>,
) -> Result<(), RegistrationError>
where
    T: UOwnedTransport + ?Sized,
{
    let key = MessageListenerKey::new(source_filter, sink_filter, &listener);
    if listeners.lock().await.contains_key(&key) {
        return Err(RegistrationError::AlreadyExists);
    }
    let owned_listener: Arc<dyn UOwnedListener> = Arc::new(MessageListener {
        inner: listener,
        stats: Arc::clone(stats),
        source_filter: source_filter.clone(),
        sink_filter: sink_filter.cloned(),
    });
    transport
        .register_owned_listener(source_filter, sink_filter, owned_listener.clone())
        .await
        .map_err(RegistrationError::from)?;

    let mut listeners = listeners.lock().await;
    match listeners.entry(key) {
        Entry::Vacant(entry) => {
            entry.insert(owned_listener);
            Ok(())
        }
        Entry::Occupied(_) => {
            drop(listeners);
            let _ = transport
                .unregister_owned_listener(source_filter, sink_filter, owned_listener)
                .await;
            Err(RegistrationError::AlreadyExists)
        }
    }
}

async fn unregister_message_listener<T>(
    transport: &T,
    listeners: &MessageListenerMap,
    source_filter: &UUri,
    sink_filter: Option<&UUri>,
    listener: Arc<dyn UListener>,
) -> Result<(), RegistrationError>
where
    T: UOwnedTransport + ?Sized,
{
    let key = MessageListenerKey::new(source_filter, sink_filter, &listener);
    let Some(owned_listener) = listeners.lock().await.remove(&key) else {
        return Err(RegistrationError::NoSuchListener);
    };
    if let Err(error) = transport
        .unregister_owned_listener(source_filter, sink_filter, owned_listener)
        .await
    {
        return Err(RegistrationError::from(error));
    }
    Ok(())
}

/// Subscriber implemented over an owned native-frame transport.
///
/// *Role: the up-L2 `Subscriber` for the owned family. Like its `UTransport`-family
/// sibling, subscription is a **service interaction**: it requires a
/// [`USubscription`](crate::core::usubscription::USubscription) client and
/// informs the uSubscription service before registering the local listener,
/// per the uProtocol specification.*
pub struct Subscriber<T>
where
    T: UOwnedTransport + ?Sized,
{
    transport: Arc<T>,
    usubscription: Arc<dyn crate::core::usubscription::USubscription>,
    listeners: MessageListenerMap,
    stats: Arc<ListenerStats>,
}

impl<T> core::fmt::Debug for Subscriber<T>
where
    T: UOwnedTransport + ?Sized,
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Subscriber").finish_non_exhaustive()
    }
}

impl<T> Subscriber<T>
where
    T: UOwnedTransport + ?Sized,
{
    /// Creates a subscriber over an owned-frame transport and a uSubscription
    /// service client.
    pub fn new(
        transport: Arc<T>,
        usubscription: Arc<dyn crate::core::usubscription::USubscription>,
    ) -> Self {
        Self {
            transport,
            usubscription,
            listeners: MessageListenerMap::default(),
            stats: Arc::default(),
        }
    }

    /// Counts of delivered frames that this subscriber's handlers did not get.
    #[must_use]
    pub fn stats(&self) -> &ListenerStats {
        &self.stats
    }

    /// Subscribes to a topic: informs the uSubscription service first, then
    /// registers the owned-frame listener on success.
    pub async fn subscribe(
        &self,
        topic: &UUri,
        handler: Arc<dyn UListener>,
        subscription_change_handler: Option<Arc<dyn SubscriptionChangeHandler>>,
    ) -> Result<(), RegistrationError> {
        super::validate_listener_topic(topic)?;
        let state = self
            .usubscription
            .subscribe(topic, None, None)
            .await
            .map_err(|status| RegistrationError::Unknown(Box::new(status)))?;
        if state != SubscriptionStatus::Subscribed && state != SubscriptionStatus::SubscribePending
        {
            return Err(RegistrationError::Unknown(Box::new(
                crate::UStatus::fail_with_code(
                    crate::UCode::FailedPrecondition,
                    format!("uSubscription service returned {state:?}"),
                ),
            )));
        }
        register_message_listener(
            &*self.transport,
            &self.listeners,
            &self.stats,
            topic,
            None,
            handler,
        )
        .await?;
        if let Some(handler) = subscription_change_handler {
            handler.on_subscription_change(topic.clone(), state);
        }
        Ok(())
    }

    /// Unsubscribes from a topic: informs the uSubscription service, then
    /// unregisters the owned-frame listener.
    pub async fn unsubscribe(
        &self,
        topic: &UUri,
        handler: Arc<dyn UListener>,
    ) -> Result<(), RegistrationError> {
        super::validate_listener_topic(topic)?;
        self.usubscription
            .unsubscribe(topic)
            .await
            .map_err(|status| RegistrationError::Unknown(Box::new(status)))?;
        unregister_message_listener(&*self.transport, &self.listeners, topic, None, handler).await
    }
}

#[async_trait]
impl<T> crate::communication::Subscriber for Subscriber<T>
where
    T: UOwnedTransport + ?Sized,
{
    async fn subscribe(
        &self,
        topic: &UUri,
        handler: Arc<dyn UListener>,
        subscription_change_handler: Option<Arc<dyn SubscriptionChangeHandler>>,
    ) -> Result<(), RegistrationError> {
        Subscriber::subscribe(self, topic, handler, subscription_change_handler).await
    }

    async fn unsubscribe(
        &self,
        topic: &UUri,
        handler: Arc<dyn UListener>,
    ) -> Result<(), RegistrationError> {
        Subscriber::unsubscribe(self, topic, handler).await
    }
}

/// Notifier implemented over an owned native-frame transport.
pub struct Notifier<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    transport: Arc<T>,
    uri_provider: Arc<P>,
    listeners: MessageListenerMap,
    stats: Arc<ListenerStats>,
}

impl<T, P> core::fmt::Debug for Notifier<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Notifier").finish_non_exhaustive()
    }
}

impl<T, P> Notifier<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    /// Creates a notifier over an owned native-frame transport.
    #[must_use]
    pub fn new(transport: Arc<T>, uri_provider: Arc<P>) -> Self {
        Self {
            transport,
            uri_provider,
            listeners: tokio::sync::Mutex::new(HashMap::new()),
            stats: Arc::default(),
        }
    }

    /// Counts of delivered frames that this notifier's listeners did not get.
    #[must_use]
    pub fn stats(&self) -> &ListenerStats {
        &self.stats
    }

    fn build_frame(
        &self,
        resource_id: u16,
        destination: &UUri,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<UOwnedFrame, NotificationError> {
        let mut builder = UMessageBuilder::notification(
            self.uri_provider.get_resource_uri(resource_id),
            destination.clone(),
        );
        builder.with_ttl(call_options.ttl());
        if let Some(message_id) = call_options.message_id() {
            builder.with_message_id(message_id.clone());
        }
        if let Some(priority) = call_options.priority() {
            builder.with_priority(priority);
        }
        let message = build_message_with_payload(&mut builder, payload)
            .map_err(|error| NotificationError::InvalidArgument(error.to_string()))?;
        frame_from_message(&message)
            .map_err(|error| NotificationError::InvalidArgument(error.to_string()))
    }

    /// Sends an owned native-frame notification.
    pub async fn notify(
        &self,
        resource_id: u16,
        destination: &UUri,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<(), NotificationError> {
        let frame = self.build_frame(resource_id, destination, call_options, payload)?;
        self.transport
            .send_owned(frame)
            .await
            .map_err(Box::from)
            .map_err(NotificationError::NotifyError)
    }

    /// Starts listening for owned native-frame notifications on a topic.
    pub async fn start_listening(
        &self,
        topic: &UUri,
        listener: Arc<dyn UListener>,
    ) -> Result<(), RegistrationError> {
        super::validate_listener_topic(topic)?;
        register_message_listener(
            &*self.transport,
            &self.listeners,
            &self.stats,
            topic,
            Some(&self.uri_provider.get_source_uri()),
            listener,
        )
        .await
    }

    /// Stops listening for owned native-frame notifications on a topic.
    pub async fn stop_listening(
        &self,
        topic: &UUri,
        listener: Arc<dyn UListener>,
    ) -> Result<(), RegistrationError> {
        super::validate_listener_topic(topic)?;
        unregister_message_listener(
            &*self.transport,
            &self.listeners,
            topic,
            Some(&self.uri_provider.get_source_uri()),
            listener,
        )
        .await
    }
}

#[async_trait]
impl<T, P> crate::communication::Notifier for Notifier<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    async fn notify(
        &self,
        resource_id: u16,
        destination: &UUri,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<(), NotificationError> {
        Notifier::notify(self, resource_id, destination, call_options, payload).await
    }

    async fn start_listening(
        &self,
        topic: &UUri,
        listener: Arc<dyn UListener>,
    ) -> Result<(), RegistrationError> {
        Notifier::start_listening(self, topic, listener).await
    }

    async fn stop_listening(
        &self,
        topic: &UUri,
        listener: Arc<dyn UListener>,
    ) -> Result<(), RegistrationError> {
        Notifier::stop_listening(self, topic, listener).await
    }
}

/// RPC client implemented over an owned native-frame transport.
pub struct RpcClient<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    transport: Arc<T>,
    uri_provider: Arc<P>,
}

impl<T, P> core::fmt::Debug for RpcClient<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RpcClient").finish_non_exhaustive()
    }
}

impl<T, P> RpcClient<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    /// Creates an RPC client over an owned native-frame transport.
    #[must_use]
    pub fn new(transport: Arc<T>, uri_provider: Arc<P>) -> Self {
        Self {
            transport,
            uri_provider,
        }
    }

    fn build_request_frame(
        &self,
        method: UUri,
        call_options: &CallOptions,
        message_id: UUID,
        payload: Option<UPayload>,
    ) -> Result<UOwnedFrame, ServiceInvocationError> {
        let mut builder = UMessageBuilder::request(
            method,
            self.uri_provider.get_source_uri(),
            call_options.ttl(),
        );
        builder.with_message_id(message_id);
        if let Some(token) = call_options.token() {
            builder.with_token(token.clone());
        }
        if let Some(priority) = call_options.priority() {
            builder.with_priority(priority);
        }
        let message = build_message_with_payload(&mut builder, payload)
            .map_err(|error| ServiceInvocationError::InvalidArgument(error.to_string()))?;
        frame_from_message(&message)
            .map_err(|error| ServiceInvocationError::InvalidArgument(error.to_string()))
    }

    fn response_payload(response: UMessage) -> Result<Option<UPayload>, ServiceInvocationError> {
        match response.commstatus() {
            Some(UCode::Ok) | None => {
                let response_payload = match (response.payload(), response.payload_encoding()) {
                    (Some(data), Some(encoding)) => Some(UPayload::new(data, encoding)),
                    // Without an encoding, this payload cannot be decoded.
                    (Some(_), None) => None,
                    (None, _) => None,
                };
                Ok(response_payload)
            }
            Some(code) => {
                let status = response.extract_protobuf().unwrap_or_else(|_| {
                    UStatus::fail_with_code(code, "failed to invoke service operation")
                });
                Err(ServiceInvocationError::from(status))
            }
        }
    }

    /// Invokes an RPC method using owned native frames.
    pub async fn invoke_method(
        &self,
        method: UUri,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<Option<UPayload>, ServiceInvocationError> {
        let message_id = call_options
            .message_id()
            .map_or_else(UUID::build, Clone::clone);
        let request_frame =
            self.build_request_frame(method.clone(), &call_options, message_id.clone(), payload)?;
        self.transport.send_owned(request_frame).await?;
        let response_frame = self
            .transport
            .receive_owned(&method, Some(&self.uri_provider.get_source_uri()))
            .await?;
        let response = crate::frame::metadata::try_project_frame_to_umessage(
            response_frame.metadata().clone(),
            response_frame.payload().cloned(),
        )
        .map_err(|error| ServiceInvocationError::InvalidArgument(error.to_string()))?;
        if response.request_id_unchecked() != &message_id {
            return Err(ServiceInvocationError::Internal(
                "received RPC response for unexpected request ID".to_string(),
            ));
        }
        Self::response_payload(response)
    }
}

#[async_trait]
impl<T, P> crate::communication::RpcClient for RpcClient<T, P>
where
    T: UOwnedTransport + ?Sized + 'static,
    P: LocalUriProvider + ?Sized,
{
    async fn invoke_method(
        &self,
        method: UUri,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<Option<UPayload>, ServiceInvocationError> {
        RpcClient::invoke_method(self, method, call_options, payload).await
    }
}

struct RequestListener<T>
where
    T: UOwnedTransport + ?Sized + 'static,
{
    request_handler: Arc<dyn crate::communication::RequestHandler>,
    transport: Weak<T>,
    stats: Arc<ServerStats>,
    endpoint_resource_id: u16,
}

impl<T> RequestListener<T>
where
    T: UOwnedTransport + ?Sized + 'static,
{
    async fn process_request(&self, request_frame: UOwnedFrame) {
        // A transport may retain this listener in its registry. Keep only a weak
        // edge there, and retain a live sender for the duration of entered work.
        let Some(transport) = self.transport.upgrade() else {
            return;
        };
        let request_message = match crate::frame::metadata::try_project_frame_to_umessage(
            request_frame.metadata().clone(),
            request_frame.payload().cloned(),
        ) {
            Ok(request_message) => request_message,
            Err(error) => {
                self.stats.rejected.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    %error,
                    endpoint_resource_id = self.endpoint_resource_id,
                    "owned RPC server rejected a request frame it could not project to a message"
                );
                return;
            }
        };
        if !request_message.is_request() {
            return;
        }
        let resource_id = request_message.sink_unchecked().resource_id();
        let request_payload = match (
            request_message.payload(),
            request_message.payload_encoding(),
        ) {
            (Some(data), Some(encoding)) => Some(UPayload::new(data, encoding)),
            // Without an encoding, this payload cannot be decoded.
            (Some(_), None) => None,
            (None, _) => None,
        };
        let mut response_builder =
            UMessageBuilder::response_for_request(request_message.attributes());
        let response = match self
            .request_handler
            .handle_request(resource_id, request_message.attributes(), request_payload)
            .await
        {
            Ok(response_payload) => {
                build_message_with_payload(&mut response_builder, response_payload)
            }
            Err(error) => {
                let status = UStatus::from(error);
                response_builder
                    .with_comm_status(status.code())
                    .build_with_protobuf_payload(&status)
            }
        };
        let response_message = match response {
            Ok(response_message) => response_message,
            Err(error) => {
                self.stats.reply_rejected.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(%error, resource_id, "owned RPC server could not build a reply");
                return;
            }
        };
        let response_frame = match frame_from_message(&response_message) {
            Ok(response_frame) => response_frame,
            Err(error) => {
                self.stats.reply_rejected.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    %error,
                    resource_id,
                    "owned RPC server could not project a reply to a frame"
                );
                return;
            }
        };
        if let Err(status) = transport.send_owned(response_frame).await {
            self.stats.send_failed.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                ?status,
                resource_id,
                "owned RPC server could not send a reply"
            );
        }
    }
}

#[async_trait]
impl<T> UOwnedListener for RequestListener<T>
where
    T: UOwnedTransport + ?Sized + 'static,
{
    async fn on_receive_owned(&self, frame: UOwnedFrame) {
        self.process_request(frame).await;
    }
}

/// Requests and replies of one owned [`RpcServer`] that no caller could be told about.
///
/// A request listener has no error return. Each delivered request frame increments
/// at most one of these counters, and a reply that was sent increments none.
///
/// The counters aggregate every endpoint of one server value. The endpoint's
/// resource ID appears only in the accompanying warning.
#[derive(Debug, Default)]
pub struct ServerStats {
    /// Request frames that could not be projected to a message. No handler was
    /// called and no reply was sent.
    pub rejected: AtomicU64,
    /// Replies that could not be built from the handler's result, or could not
    /// be projected to a frame. No reply was sent.
    pub reply_rejected: AtomicU64,
    /// Replies whose send the transport returned an error for, including an
    /// error from a conversion that the transport performs while sending. This
    /// counts the server's outcome. The transport may count its own refusal of
    /// the same send separately; counts from different layers are not a total of
    /// lost replies.
    pub send_failed: AtomicU64,
}

/// RPC server implemented over an owned native-frame transport.
///
/// Request listeners hold a weak transport reference to avoid a registry cycle.
/// An entered request temporarily retains the transport through reply completion;
/// a callback arriving after transport destruction does not invoke user code.
/// Unregister endpoints explicitly to remove them while the transport remains live.
pub struct RpcServer<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    transport: Arc<T>,
    uri_provider: Arc<P>,
    request_listeners: tokio::sync::Mutex<std::collections::HashMap<u16, Arc<dyn UOwnedListener>>>,
    stats: Arc<ServerStats>,
}

impl<T, P> core::fmt::Debug for RpcServer<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RpcServer").finish_non_exhaustive()
    }
}

impl<T, P> RpcServer<T, P>
where
    T: UOwnedTransport + ?Sized + 'static,
    P: LocalUriProvider + ?Sized,
{
    /// Creates an RPC server over an owned native-frame transport.
    #[must_use]
    pub fn new(transport: Arc<T>, uri_provider: Arc<P>) -> Self {
        Self {
            transport,
            uri_provider,
            request_listeners: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            stats: Arc::default(),
        }
    }

    /// Counts of requests and replies that no caller could be told about.
    #[must_use]
    pub fn stats(&self) -> &ServerStats {
        &self.stats
    }

    fn validate_sink_filter(filter: &UUri) -> Result<(), RegistrationError> {
        if !filter.is_rpc_method() {
            return Err(RegistrationError::InvalidFilter(
                "RPC endpoint's resource ID must be in range [0x0001, 0x7FFF]".to_string(),
            ));
        }
        Ok(())
    }

    fn validate_origin_filter(filter: Option<&UUri>) -> Result<(), RegistrationError> {
        if let Some(uri) = filter {
            if !uri.is_rpc_response() {
                return Err(RegistrationError::InvalidFilter(
                    "origin filter's resource ID must be 0".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Registers an owned RPC endpoint.
    pub async fn register_endpoint(
        &self,
        origin_filter: Option<&UUri>,
        resource_id: u16,
        request_handler: Arc<dyn crate::communication::RequestHandler>,
    ) -> Result<(), RegistrationError> {
        Self::validate_origin_filter(origin_filter)?;
        let sink_filter = self.uri_provider.get_resource_uri(resource_id);
        Self::validate_sink_filter(&sink_filter)?;
        let mut listener_map = self.request_listeners.lock().await;
        if listener_map.contains_key(&resource_id) {
            return Err(RegistrationError::MaxListenersExceeded);
        }
        let listener: Arc<dyn UOwnedListener> = Arc::new(RequestListener {
            request_handler,
            transport: Arc::downgrade(&self.transport),
            stats: Arc::clone(&self.stats),
            endpoint_resource_id: resource_id,
        });
        self.transport
            .register_owned_listener(
                origin_filter.unwrap_or(&UUri::any_with_resource_id(
                    crate::uri::RESOURCE_ID_RESPONSE,
                )),
                Some(&sink_filter),
                listener.clone(),
            )
            .await
            .map_err(RegistrationError::from)?;
        listener_map.insert(resource_id, listener);
        Ok(())
    }

    /// Unregisters an owned RPC endpoint.
    pub async fn unregister_endpoint(
        &self,
        origin_filter: Option<&UUri>,
        resource_id: u16,
        _request_handler: Arc<dyn crate::communication::RequestHandler>,
    ) -> Result<(), RegistrationError> {
        Self::validate_origin_filter(origin_filter)?;
        let sink_filter = self.uri_provider.get_resource_uri(resource_id);
        Self::validate_sink_filter(&sink_filter)?;
        let mut listener_map = self.request_listeners.lock().await;
        let Some(listener) = listener_map.remove(&resource_id) else {
            return Err(RegistrationError::NoSuchListener);
        };
        self.transport
            .unregister_owned_listener(
                origin_filter.unwrap_or(&UUri::any_with_resource_id(
                    crate::uri::RESOURCE_ID_RESPONSE,
                )),
                Some(&sink_filter),
                listener,
            )
            .await
            .map_err(RegistrationError::from)
    }
}

#[async_trait]
impl<T, P> crate::communication::RpcServer for RpcServer<T, P>
where
    T: UOwnedTransport + ?Sized + 'static,
    P: LocalUriProvider + ?Sized,
{
    async fn register_endpoint(
        &self,
        origin_filter: Option<&UUri>,
        resource_id: u16,
        request_handler: Arc<dyn crate::communication::RequestHandler>,
    ) -> Result<(), RegistrationError> {
        RpcServer::register_endpoint(self, origin_filter, resource_id, request_handler).await
    }

    async fn unregister_endpoint(
        &self,
        origin_filter: Option<&UUri>,
        resource_id: u16,
        request_handler: Arc<dyn crate::communication::RequestHandler>,
    ) -> Result<(), RegistrationError> {
        RpcServer::unregister_endpoint(self, origin_filter, resource_id, request_handler).await
    }
}

/// Publisher implemented over an owned native-frame transport.
pub struct Publisher<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    transport: Arc<T>,
    uri_provider: Arc<P>,
}

impl<T, P> core::fmt::Debug for Publisher<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Publisher").finish_non_exhaustive()
    }
}

impl<T, P> Publisher<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    /// Creates a publisher over an owned native-frame transport.
    #[must_use]
    pub fn new(transport: Arc<T>, uri_provider: Arc<P>) -> Self {
        Self {
            transport,
            uri_provider,
        }
    }

    fn build_frame(
        &self,
        resource_id: u16,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<UOwnedFrame, PubSubError> {
        let mut builder = UMessageBuilder::publish(self.uri_provider.get_resource_uri(resource_id));
        builder.with_ttl(call_options.ttl());
        if let Some(message_id) = call_options.message_id() {
            builder.with_message_id(message_id.clone());
        }
        if let Some(priority) = call_options.priority() {
            builder.with_priority(priority);
        }
        let message = match payload {
            Some(payload) => {
                builder.build_with_payload(payload.payload().clone(), payload.payload_encoding())
            }
            None => builder.build(),
        }
        .map_err(|error| {
            PubSubError::InvalidArgument(format!(
                "failed to create Publish message from parameters: {error}"
            ))
        })?;
        let metadata = crate::frame::metadata::try_project_umessage_to_frame_metadata(&message)
            .map_err(|error| {
                PubSubError::InvalidArgument(format!(
                    "failed to create owned Publish frame metadata from parameters: {error}"
                ))
            })?;
        UOwnedFrame::new(metadata, message.payload()).map_err(|error| {
            PubSubError::InvalidArgument(format!(
                "failed to create owned Publish frame from parameters: {error}"
            ))
        })
    }

    /// Publishes an owned native-frame message.
    pub async fn publish(
        &self,
        resource_id: u16,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<(), PubSubError> {
        let frame = self.build_frame(resource_id, call_options, payload)?;
        self.transport
            .send_owned(frame)
            .await
            .map_err(Box::from)
            .map_err(PubSubError::PublishError)
    }
}

#[async_trait]
impl<T, P> crate::communication::Publisher for Publisher<T, P>
where
    T: UOwnedTransport + ?Sized,
    P: LocalUriProvider + ?Sized,
{
    async fn publish(
        &self,
        resource_id: u16,
        call_options: CallOptions,
        payload: Option<UPayload>,
    ) -> Result<(), PubSubError> {
        Publisher::publish(self, resource_id, call_options, payload).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;
    use crate::test_support::RecordingMessageListener;
    use crate::{
        PayloadEncoding, StaticUriProvider, UAttributes, UCode, UOwnedFrame, UOwnedTransportImpl,
        UStatus,
    };

    struct RecordingOwnedTransport {
        sent: Mutex<Vec<UOwnedFrame>>,
        received: Mutex<VecDeque<UOwnedFrame>>,
        listener: Mutex<Option<Arc<dyn UOwnedListener>>>,
        lifecycle: Option<Arc<Mutex<Vec<&'static str>>>>,
    }

    impl RecordingOwnedTransport {
        fn new() -> Self {
            Self {
                sent: Mutex::new(Vec::new()),
                received: Mutex::new(VecDeque::new()),
                listener: Mutex::new(None),
                lifecycle: None,
            }
        }

        fn with_lifecycle(lifecycle: Arc<Mutex<Vec<&'static str>>>) -> Self {
            Self {
                lifecycle: Some(lifecycle),
                ..Self::new()
            }
        }

        fn record_lifecycle(&self, event: &'static str) {
            if let Some(lifecycle) = &self.lifecycle {
                lifecycle
                    .lock()
                    .expect("lifecycle lock poisoned")
                    .push(event);
            }
        }

        fn sent_frames(&self) -> Vec<UOwnedFrame> {
            self.sent.lock().expect("sent lock poisoned").clone()
        }

        fn push_received(&self, frame: UOwnedFrame) {
            self.received
                .lock()
                .expect("received lock poisoned")
                .push_back(frame);
        }

        fn registered_listener(&self) -> Arc<dyn UOwnedListener> {
            self.listener
                .lock()
                .expect("listener lock poisoned")
                .as_ref()
                .expect("listener registered")
                .clone()
        }
    }

    #[async_trait]
    impl UOwnedTransportImpl for RecordingOwnedTransport {
        async fn send_validated_owned(&self, frame: UOwnedFrame) -> Result<(), UStatus> {
            self.sent.lock().expect("sent lock poisoned").push(frame);
            Ok(())
        }

        async fn receive_validated_owned(
            &self,
            _source_filter: &UUri,
            _sink_filter: Option<&UUri>,
        ) -> Result<UOwnedFrame, UStatus> {
            self.received
                .lock()
                .expect("received lock poisoned")
                .pop_front()
                .ok_or_else(|| UStatus::fail_with_code(UCode::NotFound, "no queued frame"))
        }

        async fn register_validated_owned_listener(
            &self,
            _source_filter: &UUri,
            _sink_filter: Option<&UUri>,
            listener: Arc<dyn UOwnedListener>,
        ) -> Result<(), UStatus> {
            self.record_lifecycle("register");
            *self.listener.lock().expect("listener lock poisoned") = Some(listener);
            Ok(())
        }

        async fn unregister_validated_owned_listener(
            &self,
            _source_filter: &UUri,
            _sink_filter: Option<&UUri>,
            _listener: Arc<dyn UOwnedListener>,
        ) -> Result<(), UStatus> {
            self.record_lifecycle("unregister");
            *self.listener.lock().expect("listener lock poisoned") = None;
            Ok(())
        }
    }

    fn uri_provider() -> Arc<StaticUriProvider> {
        Arc::new(StaticUriProvider::new("", 0x0001_0005, 0x02).expect("uri provider"))
    }

    fn method_uri() -> UUri {
        uri_provider().get_resource_uri(0x1000)
    }

    fn message_frame(message: &UMessage) -> UOwnedFrame {
        frame_from_message(message).expect("frame")
    }

    #[tokio::test]
    async fn publish_rejects_invalid_topic() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let publisher = Publisher::new(transport.clone(), uri_provider());

        let result = publisher
            .publish(0x1000, CallOptions::for_publish(None, None, None), None)
            .await;

        assert!(matches!(result, Err(PubSubError::InvalidArgument(_))));
        assert!(transport.sent_frames().is_empty());
    }

    struct FailingOwnedTransport;

    #[async_trait]
    impl UOwnedTransportImpl for FailingOwnedTransport {
        async fn send_validated_owned(&self, _frame: UOwnedFrame) -> Result<(), UStatus> {
            Err(UStatus::fail_with_code(
                UCode::Unavailable,
                "transport unavailable",
            ))
        }
    }

    #[tokio::test]
    async fn publish_maps_transport_error() {
        let publisher = Publisher::new(Arc::new(FailingOwnedTransport), uri_provider());

        let result = publisher
            .publish(0x9A00, CallOptions::for_publish(None, None, None), None)
            .await;

        assert!(matches!(result, Err(PubSubError::PublishError(_))));
    }

    #[derive(Default)]
    struct StubUSubscription {
        lifecycle: Option<Arc<Mutex<Vec<&'static str>>>>,
    }

    impl StubUSubscription {
        fn recording(lifecycle: Arc<Mutex<Vec<&'static str>>>) -> Self {
            Self {
                lifecycle: Some(lifecycle),
            }
        }

        fn record_lifecycle(&self, event: &'static str) {
            if let Some(lifecycle) = &self.lifecycle {
                lifecycle
                    .lock()
                    .expect("lifecycle lock poisoned")
                    .push(event);
            }
        }
    }

    #[async_trait]
    impl crate::core::usubscription::USubscription for StubUSubscription {
        async fn subscribe(
            &self,
            _topic: &UUri,
            _expiration: Option<u64>,
            _min_sample_period: Option<u32>,
        ) -> Result<SubscriptionStatus, crate::UStatus> {
            self.record_lifecycle("subscribe");
            Ok(SubscriptionStatus::Subscribed)
        }
        async fn unsubscribe(&self, _topic: &UUri) -> Result<(), crate::UStatus> {
            self.record_lifecycle("unsubscribe");
            Ok(())
        }
        async fn fetch_subscriptions_by_topic(
            &self,
            _topic: &UUri,
        ) -> Result<Vec<crate::core::usubscription::SubscriptionInfo>, crate::UStatus> {
            Ok(Vec::new())
        }
        async fn fetch_subscriptions_by_subscriber(
            &self,
            _subscriber: &UUri,
        ) -> Result<Vec<crate::core::usubscription::SubscriptionInfo>, crate::UStatus> {
            Ok(Vec::new())
        }
        async fn register_for_notifications(&self, _topic: &UUri) -> Result<(), crate::UStatus> {
            Ok(())
        }
        async fn unregister_for_notifications(&self, _topic: &UUri) -> Result<(), crate::UStatus> {
            Ok(())
        }
        async fn fetch_subscribers(&self, _topic: &UUri) -> Result<Vec<UUri>, crate::UStatus> {
            Ok(Vec::new())
        }
        async fn reset(
            &self,
            _reason: crate::core::usubscription::ResetReason,
            _message: Option<String>,
        ) -> Result<(), crate::UStatus> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn subscriber_registers_owned_listener_and_delivers_messages() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let subscriber = Subscriber::new(transport.clone(), Arc::new(StubUSubscription::default()));
        let topic = uri_provider().get_resource_uri(0x9A00);
        let listener = Arc::new(RecordingMessageListener::default());

        subscriber
            .subscribe(&topic, listener.clone(), None)
            .await
            .expect("subscriber registered");
        let message = UMessageBuilder::publish(topic.clone())
            .build_with_payload("event", PayloadEncoding::TEXT)
            .expect("publish message");
        transport
            .registered_listener()
            .on_receive_owned(message_frame(&message))
            .await;

        let messages = listener.messages();
        assert_eq!(messages.len(), 1);
        let message = messages.first().expect("one received message");
        assert!(message.is_publish());
        assert_eq!(message.payload(), Some(bytes::Bytes::from_static(b"event")));

        subscriber
            .unsubscribe(&topic, listener)
            .await
            .expect("subscriber unregistered");
    }

    #[tokio::test]
    async fn subscriber_contacts_usubscription_before_listener_changes() {
        let lifecycle = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(RecordingOwnedTransport::with_lifecycle(lifecycle.clone()));
        let subscriber = Subscriber::new(
            transport,
            Arc::new(StubUSubscription::recording(lifecycle.clone())),
        );
        let topic = uri_provider().get_resource_uri(0x9A00);
        let listener = Arc::new(RecordingMessageListener::default());

        subscriber
            .subscribe(&topic, listener.clone(), None)
            .await
            .expect("subscriber registered");
        subscriber
            .unsubscribe(&topic, listener)
            .await
            .expect("subscriber unregistered");

        assert_eq!(
            *lifecycle.lock().expect("lifecycle lock poisoned"),
            ["subscribe", "register", "unsubscribe", "unregister"]
        );
    }

    #[tokio::test]
    async fn notifier_sends_and_listens_with_owned_frames() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let notifier = Notifier::new(transport.clone(), uri_provider());
        let topic = uri_provider().get_resource_uri(0xD100);
        let listener = Arc::new(RecordingMessageListener::default());

        notifier
            .start_listening(&topic, listener.clone())
            .await
            .expect("notifier listener registered");
        let notification =
            UMessageBuilder::notification(topic.clone(), uri_provider().get_source_uri())
                .build_with_payload("notification", PayloadEncoding::TEXT)
                .expect("notification message");
        transport
            .registered_listener()
            .on_receive_owned(message_frame(&notification))
            .await;

        notifier
            .notify(
                0xD100,
                &uri_provider().get_source_uri(),
                CallOptions::for_notification(None, None, None),
                Some(UPayload::new("notify", PayloadEncoding::TEXT)),
            )
            .await
            .expect("notification sent");

        let messages = listener.messages();
        assert_eq!(messages.len(), 1);
        let message = messages.first().expect("one received message");
        assert!(message.is_notification());
        assert_eq!(
            message.payload(),
            Some(bytes::Bytes::from_static(b"notification"))
        );
        let frames = transport.sent_frames();
        assert_eq!(frames.len(), 1);
        let sent = message_from_frame(frames.first().expect("one sent frame").clone())
            .expect("sent notification");
        assert!(sent.is_notification());
        assert_eq!(sent.payload(), Some(bytes::Bytes::from_static(b"notify")));

        notifier
            .stop_listening(&topic, listener)
            .await
            .expect("notifier listener unregistered");
    }

    #[tokio::test]
    async fn rpc_client_sends_request_and_returns_response_payload() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let client = RpcClient::new(transport.clone(), uri_provider());
        let request_id = UUID::build();
        let request =
            UMessageBuilder::request(method_uri(), uri_provider().get_source_uri(), 5_000)
                .with_message_id(request_id.clone())
                .build_with_payload("request", PayloadEncoding::TEXT)
                .expect("request");
        let response = UMessageBuilder::response_for_request(request.attributes())
            .build_with_payload("response", PayloadEncoding::TEXT)
            .expect("response");
        transport.push_received(message_frame(&response));

        let result = client
            .invoke_method(
                method_uri(),
                CallOptions::for_rpc_request(5_000, Some(request_id), None, None),
                Some(UPayload::new("request", PayloadEncoding::TEXT)),
            )
            .await
            .expect("rpc succeeds")
            .expect("response payload");

        assert_eq!(result.payload(), &bytes::Bytes::from_static(b"response"));
        let frames = transport.sent_frames();
        assert_eq!(frames.len(), 1);
        let frame = frames.first().expect("one sent frame");
        let sent = crate::frame::metadata::try_project_frame_to_umessage(
            frame.metadata().clone(),
            frame.payload().cloned(),
        )
        .expect("sent request");
        assert!(sent.is_request());
        assert_eq!(sent.payload(), Some(bytes::Bytes::from_static(b"request")));
    }

    struct EchoHandler;

    #[async_trait]
    impl crate::communication::RequestHandler for EchoHandler {
        async fn handle_request(
            &self,
            resource_id: u16,
            message_attributes: &UAttributes,
            request_payload: Option<UPayload>,
        ) -> Result<Option<UPayload>, ServiceInvocationError> {
            assert_eq!(resource_id, 0x1000);
            assert!(message_attributes.is_request());
            Ok(request_payload)
        }
    }

    #[tokio::test]
    async fn rpc_server_registers_listener_and_sends_response() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let weak_transport = Arc::downgrade(&transport);
        let server = RpcServer::new(transport.clone(), uri_provider());
        server
            .register_endpoint(None, 0x1000, Arc::new(EchoHandler))
            .await
            .expect("endpoint registered");
        let request =
            UMessageBuilder::request(method_uri(), uri_provider().get_source_uri(), 5_000)
                .build_with_payload("server request", PayloadEncoding::TEXT)
                .expect("request");

        transport
            .registered_listener()
            .on_receive_owned(message_frame(&request))
            .await;

        let frames = transport.sent_frames();
        assert_eq!(frames.len(), 1);
        let frame = frames.first().expect("one sent frame");
        let response = crate::frame::metadata::try_project_frame_to_umessage(
            frame.metadata().clone(),
            frame.payload().cloned(),
        )
        .expect("response");
        assert!(response.is_response());
        assert_eq!(
            response.payload(),
            Some(bytes::Bytes::from_static(b"server request"))
        );
        assert_eq!(response.request_id_unchecked(), request.id());
        drop(server);
        drop(transport);
        assert!(
            weak_transport.upgrade().is_none(),
            "listener registry must not retain its transport in a cycle"
        );
    }

    #[tokio::test]
    async fn owned_request_keeps_transport_only_while_entered() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct HeldRequest {
            entered: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
            calls: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl RequestHandler for HeldRequest {
            async fn handle_request(
                &self,
                _: u16,
                _: &UAttributes,
                request: Option<UPayload>,
            ) -> Result<Option<UPayload>, ServiceInvocationError> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                self.entered.notify_one();
                self.release.notified().await;
                Ok(request)
            }
        }
        let transport = Arc::new(RecordingOwnedTransport::new());
        let weak = Arc::downgrade(&transport);
        let server = RpcServer::new(Arc::clone(&transport), uri_provider());
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        server
            .register_endpoint(
                None,
                0x1000,
                Arc::new(HeldRequest {
                    entered: Arc::clone(&entered),
                    release: Arc::clone(&release),
                    calls: Arc::clone(&calls),
                }),
            )
            .await
            .unwrap();
        let request = UMessageBuilder::request(method_uri(), uri_provider().get_source_uri(), 5000)
            .build()
            .unwrap();
        let listener = transport.registered_listener();
        let frame = message_frame(&request);
        let delivery = tokio::spawn({
            let listener = Arc::clone(&listener);
            async move {
                listener.on_receive_owned(frame).await;
            }
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        drop(server);
        drop(transport);
        assert!(
            weak.upgrade().is_some(),
            "entered request retains its reply sender"
        );
        release.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(5), delivery)
            .await
            .unwrap()
            .unwrap();
        assert!(
            weak.upgrade().is_none(),
            "completed callback releases the transport"
        );
        listener.on_receive_owned(message_frame(&request)).await;
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "late callback must not invoke user code after transport destruction"
        );
    }

    // Purpose: an owned listener projects a Publish frame that carries a routing
    // sink to a message that keeps the sink, and counts no rejection.
    // Oracle: the inner listener records one message, whose sink is the routing
    // sink, and `rejected` is 0.
    // Not established: registration or transport delivery; the listener is
    // called directly.
    #[tokio::test]
    async fn message_listener_keeps_publish_routing_sink() {
        let sink = UUri::try_from_parts("vcu.othervin", 0xFFFF_FFFF, 0xFF, 0xFFFF)
            .expect("failed to create routing sink URI");
        let source = UUri::try_from_parts("vehicle", 0x0001_4210, 0x01, 0x9000)
            .expect("failed to create topic");
        let attributes = UAttributes {
            commstatus: None,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority: None,
            reqid: None,
            sink: Some(sink.clone()),
            source: source.clone(),
            token: None,
            traceparent: None,
            ttl: None,
            type_: crate::UMessageType::Publish,
        };
        let metadata = attributes
            .try_project_to_frame_metadata()
            .expect("routing sink projects to frame metadata");
        let frame = UOwnedFrame::new(metadata, None).expect("frame with routing sink");
        let inner = Arc::new(RecordingMessageListener::default());
        let stats = Arc::new(ListenerStats::default());
        let listener = MessageListener {
            inner: inner.clone(),
            stats: stats.clone(),
            source_filter: source,
            sink_filter: Some(UUri::any()),
        };
        listener.on_receive_owned(frame).await;
        let messages = inner.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages.first().and_then(UMessage::sink), Some(&sink));
        assert_eq!(stats.rejected.load(Ordering::Relaxed), 0);
    }

    fn sub_millisecond_ttl() -> std::time::Duration {
        std::time::Duration::from_micros(1_500)
    }

    // Purpose: a subscriber counts a delivered frame that cannot be projected to a
    // message once, and does not count a frame it delivers.
    // Oracle: the handler records one message, and `rejected` is 1 after one
    // rejected and one delivered frame.
    // Not established: rejections below this listener. `ClassicCarriageStats`
    // and the selected-wire owned transports' `OwnedWireStats` count the
    // listener-side ones; a frame they reject never reaches this listener.
    #[tokio::test]
    async fn subscriber_counts_a_frame_it_cannot_project_once() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let subscriber = Subscriber::new(transport.clone(), Arc::new(StubUSubscription::default()));
        let topic = uri_provider().get_resource_uri(0x9A00);
        let listener = Arc::new(RecordingMessageListener::default());
        subscriber
            .subscribe(&topic, listener.clone(), None)
            .await
            .expect("subscriber registered");
        let metadata = crate::frame::metadata::UFrameMetadata::publish(topic.clone())
            .with_ttl(sub_millisecond_ttl())
            .build()
            .expect("publish metadata with sub-millisecond TTL");
        let rejected = UOwnedFrame::new(metadata, None).expect("frame");
        let delivered = UMessageBuilder::publish(topic)
            .build_with_payload("event", PayloadEncoding::TEXT)
            .expect("publish message");

        let registered = transport.registered_listener();
        registered.on_receive_owned(rejected).await;
        registered.on_receive_owned(message_frame(&delivered)).await;

        assert_eq!(listener.messages().len(), 1);
        assert_eq!(subscriber.stats().rejected.load(Ordering::Relaxed), 1);
    }

    #[derive(Default)]
    struct CountingHandler {
        calls: std::sync::atomic::AtomicUsize,
        reply: Option<UPayload>,
    }

    #[async_trait]
    impl crate::communication::RequestHandler for CountingHandler {
        async fn handle_request(
            &self,
            _resource_id: u16,
            _message_attributes: &UAttributes,
            _request_payload: Option<UPayload>,
        ) -> Result<Option<UPayload>, ServiceInvocationError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(self.reply.clone())
        }
    }

    fn server_counts(stats: &ServerStats) -> (u64, u64, u64) {
        (
            stats.rejected.load(Ordering::Relaxed),
            stats.reply_rejected.load(Ordering::Relaxed),
            stats.send_failed.load(Ordering::Relaxed),
        )
    }

    // Purpose: an RPC server counts a request frame that cannot be projected to a
    // message under `rejected` alone, calls no handler and sends nothing.
    // Oracle: counts are (1, 0, 0), the handler was not called and no frame was sent.
    #[tokio::test]
    async fn rpc_server_counts_a_request_it_cannot_project() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let server = RpcServer::new(transport.clone(), uri_provider());
        let handler = Arc::new(CountingHandler::default());
        server
            .register_endpoint(None, 0x1000, handler.clone())
            .await
            .expect("endpoint registered");
        let metadata = crate::frame::metadata::UFrameMetadata::request(
            method_uri(),
            uri_provider().get_source_uri(),
            sub_millisecond_ttl(),
        )
        .build()
        .expect("request metadata with sub-millisecond TTL");
        let request = UOwnedFrame::new(metadata, None).expect("frame");

        transport
            .registered_listener()
            .on_receive_owned(request)
            .await;

        assert_eq!(server_counts(server.stats()), (1, 0, 0));
        assert_eq!(handler.calls.load(Ordering::Relaxed), 0);
        assert!(transport.sent_frames().is_empty());
    }

    // Purpose: an RPC server counts a reply that cannot be built under
    // `reply_rejected` alone and sends nothing.
    // Oracle: counts are (0, 1, 0), the handler was called once and no frame was
    // sent. The handler returns a payload in the reserved encoding range, which
    // the response builder refuses to originate.
    #[tokio::test]
    async fn rpc_server_counts_a_reply_it_cannot_build() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let server = RpcServer::new(transport.clone(), uri_provider());
        let handler = Arc::new(CountingHandler {
            reply: Some(UPayload::new(
                "reply",
                PayloadEncoding::from_id(0xE000).expect("reserved encoding identifier"),
            )),
            ..CountingHandler::default()
        });
        server
            .register_endpoint(None, 0x1000, handler.clone())
            .await
            .expect("endpoint registered");
        let request =
            UMessageBuilder::request(method_uri(), uri_provider().get_source_uri(), 5_000)
                .build()
                .expect("request");

        transport
            .registered_listener()
            .on_receive_owned(message_frame(&request))
            .await;

        assert_eq!(server_counts(server.stats()), (0, 1, 0));
        assert_eq!(handler.calls.load(Ordering::Relaxed), 1);
        assert!(transport.sent_frames().is_empty());
    }

    // Purpose: a reply whose send the transport refuses is counted under
    // `send_failed` alone.
    // Oracle: counts are (0, 0, 1).
    #[tokio::test]
    async fn rpc_server_counts_a_reply_the_transport_refuses() {
        let transport = Arc::new(FailingOwnedTransport);
        let stats = Arc::new(ServerStats::default());
        let listener = RequestListener {
            request_handler: Arc::new(CountingHandler::default()),
            transport: Arc::downgrade(&transport),
            stats: stats.clone(),
            endpoint_resource_id: 0x1000,
        };
        let request =
            UMessageBuilder::request(method_uri(), uri_provider().get_source_uri(), 5_000)
                .build()
                .expect("request");

        listener.on_receive_owned(message_frame(&request)).await;

        assert_eq!(server_counts(&stats), (0, 0, 1));
    }

    // Purpose: a request answered and sent leaves every server count at 0.
    // Oracle: counts are (0, 0, 0) and one frame was sent.
    #[tokio::test]
    async fn rpc_server_counts_nothing_for_a_sent_reply() {
        let transport = Arc::new(RecordingOwnedTransport::new());
        let server = RpcServer::new(transport.clone(), uri_provider());
        server
            .register_endpoint(None, 0x1000, Arc::new(CountingHandler::default()))
            .await
            .expect("endpoint registered");
        let request =
            UMessageBuilder::request(method_uri(), uri_provider().get_source_uri(), 5_000)
                .build()
                .expect("request");

        transport
            .registered_listener()
            .on_receive_owned(message_frame(&request))
            .await;

        assert_eq!(server_counts(server.stats()), (0, 0, 0));
        assert_eq!(transport.sent_frames().len(), 1);
    }
}

#[cfg(all(
    test,
    feature = "protobuf-support",
    feature = "selected-wire-transport-adapter",
    feature = "typed-communication"
))]
mod selected_wire_tests {
    use std::sync::Mutex;

    use protobuf::well_known_types::wrappers::StringValue;

    use super::*;
    use crate::wire::{ProtobufWire, UFrameFieldsMetadataCodec};
    use crate::wire_transport::{
        PreparedOwnedFrame, UHasWire, UOwnedTransportCore, UWithNativePrefixWire,
    };
    use crate::UStatus;

    #[derive(Clone, Default)]
    struct RecordingOwnedCore {
        sent: Arc<Mutex<Vec<PreparedOwnedFrame>>>,
    }

    impl RecordingOwnedCore {
        fn sent_payloads(&self) -> Vec<Option<bytes::Bytes>> {
            self.sent
                .lock()
                .expect("sent lock poisoned")
                .iter()
                .map(|frame| frame.payload().cloned())
                .collect()
        }
    }

    #[async_trait]
    impl UOwnedTransportCore for RecordingOwnedCore {
        async fn send_prepared_owned(&self, frame: PreparedOwnedFrame) -> Result<(), UStatus> {
            self.sent.lock().expect("sent lock poisoned").push(frame);
            Ok(())
        }
    }

    fn uri_provider() -> Arc<crate::StaticUriProvider> {
        Arc::new(crate::StaticUriProvider::new("", 0x0001_0005, 0x02).expect("uri provider"))
    }

    #[tokio::test]
    async fn typed_payload_mapping_is_admitted_against_existing_preset() {
        let core = RecordingOwnedCore::default();
        let transport = Arc::new(core.clone().into_native_prefix_wire_transport(ProtobufWire));
        assert_eq!(transport.wire(), &ProtobufWire);
        let publisher = crate::communication::typed::Endpoint::new(
            crate::communication::typed::Serialized::<_, crate::ProtobufPayload>::new(
                transport,
                crate::PayloadDecodeLimit::new(1024),
                crate::RegistrationConfig {
                    capacity: 2,
                    overflow: crate::OverflowPolicy::DropNewest,
                },
            )
            .unwrap(),
            uri_provider(),
        )
        .publisher::<StringValue>(
            0x9A00,
            crate::communication::typed::PublishOptions::default(),
        )
        .unwrap();
        let payload = StringValue {
            value: "typed".to_string(),
            ..Default::default()
        };

        publisher
            .publish(&payload)
            .await
            .expect("typed publish succeeds");

        let payloads = core.sent_payloads();
        assert_eq!(payloads.len(), 1);
        assert!(payloads
            .first()
            .expect("one sent payload")
            .as_ref()
            .is_some_and(|payload| !payload.is_empty()));
        let _: UFrameFieldsMetadataCodec = UFrameFieldsMetadataCodec;
    }
}
