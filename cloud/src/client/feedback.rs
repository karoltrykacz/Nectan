use crate::{
    api::feedback::{FeedbackReceipt, SubmitFeedbackRequest},
    client::CloudClient,
    comment::Comment,
};

impl CloudClient {
    pub async fn submit_feedback(
        &self,
        message: Comment,
    ) -> anyhow::Result<FeedbackReceipt> {
        self.post("feedback", &SubmitFeedbackRequest { message })
            .await
    }
}
