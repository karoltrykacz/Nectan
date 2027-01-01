use crate::{
    api::activity_log::{
        ActivityCursor, ListActivityLogRequest,
        ListActivityLogResponse,
    },
    client::CloudClient,
};
use uuid::Uuid;

impl CloudClient {
    pub async fn list_activity(
        &self,
        drive_id: Uuid,
        cursor: Option<ActivityCursor>,
    ) -> anyhow::Result<ListActivityLogResponse> {
        self.post(
            "drives/activity/list",
            &ListActivityLogRequest { drive_id, cursor },
        )
        .await
    }
}
