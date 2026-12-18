use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::frecent::FrecentItem;

#[derive(Debug, Serialize, Deserialize)]
pub struct BumpFrecentRequest {
    pub item: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListFrecentResponse {
    pub frecent: Vec<FrecentItem>,
}
