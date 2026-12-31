use serde::{Deserialize, Serialize};

const GB: i64 = 1000 * 1000 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Plan {
    Unpaid,
    Starter,
    Standard,
    Pro,
    Ultra,
}

impl Plan {
    pub fn storage(&self) -> i64 {
        match self {
            Plan::Unpaid => GB,
            Plan::Starter => 50 * GB,
            Plan::Standard => 500 * GB,
            Plan::Pro => 2000 * GB,
            Plan::Ultra => 5000 * GB,
        }
    }
}
