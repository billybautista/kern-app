//! Broadcast notification bus routing server notifications by topic.
//!
//! Each published event carries the set of target [`Topic`]s so a WebSocket
//! connection subscribed to multiple matching topics (for example both `system`
//! and `feature:<id>`) receives the notification exactly once.

use protocol::{
    FeatureStatus, FeatureSummary, HumanTaskItem, ProviderInfo, ProvidersChangedParams,
    ServerNotification, SystemActivityChangedParams, SystemFeatureFinishedParams, SystemLogParams,
    TaskCreatedParams, TaskResolvedParams, Topic,
};
use tokio::sync::broadcast;

/// Room for a burst of fragments: a subscriber that falls behind loses events.
const BUS_CAPACITY: usize = 8192;

/// One notification tagged with all topics it targets.
#[derive(Debug, Clone)]
pub struct PublishedEvent {
    pub topics: Vec<Topic>,
    pub notification: ServerNotification,
}

/// Shared broadcast channel delivering [`PublishedEvent`]s to WebSocket loops.
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<PublishedEvent>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _rx) = broadcast::channel(BUS_CAPACITY);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PublishedEvent> {
        self.tx.subscribe()
    }

    pub fn publish(&self, topics: Vec<Topic>, notification: ServerNotification) {
        let _ = self.tx.send(PublishedEvent {
            topics,
            notification,
        });
    }

    pub fn publish_system_log(&self, params: SystemLogParams) {
        self.publish(vec![Topic::System], ServerNotification::SystemLog(params));
    }

    /// Publishes `task.created` to both `system` and `feature:<id>`.
    pub fn publish_task_created(&self, task: HumanTaskItem) {
        let feature_topic = Topic::Feature(task.feature_id.clone());
        self.publish(
            vec![Topic::System, feature_topic],
            ServerNotification::TaskCreated(TaskCreatedParams { task }),
        );
    }

    /// Publishes `task.resolved` to both `system` and `feature:<id>`.
    pub fn publish_task_resolved(
        &self,
        task: HumanTaskItem,
        feature_status: FeatureStatus,
        remaining_pending_tasks: u32,
    ) {
        let feature_topic = Topic::Feature(task.feature_id.clone());
        self.publish(
            vec![Topic::System, feature_topic],
            ServerNotification::TaskResolved(TaskResolvedParams {
                task,
                feature_status,
                remaining_pending_tasks,
            }),
        );
    }

    /// Asks subscribers to reload [`system.activity`].
    pub fn publish_activity_changed(&self) {
        self.publish(
            vec![Topic::System],
            ServerNotification::ActivityChanged(SystemActivityChangedParams {}),
        );
    }

    /// Publishes one terminal transition. `event_id` stays stable for redelivery.
    pub fn publish_feature_finished(&self, feature: FeatureSummary, event_id: String) {
        self.publish(
            vec![Topic::System],
            ServerNotification::FeatureFinished(SystemFeatureFinishedParams { feature, event_id }),
        );
    }

    /// Publishes `providers.changed` to the `system` topic.
    pub fn publish_providers_changed(&self, providers: Vec<ProviderInfo>, checked_at: String) {
        self.publish(
            vec![Topic::System],
            ServerNotification::ProvidersChanged(ProvidersChangedParams {
                providers,
                checked_at,
            }),
        );
    }
}
