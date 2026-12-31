use crate::crypto::ml_e_key_serde;
use email_address::EmailAddress;
use ml_kem::{MlKem1024, kem::EncapsulationKey};
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::borrow::Borrow;
use std::hash::{Hash, Hasher};
use std::{collections::HashSet, sync::Arc};
use tokio::sync::Mutex;
use uuid::Uuid;

#[serde_as]
#[derive(Clone, Serialize, Deserialize)]
pub struct Contact {
    user_id: Uuid,
    email: EmailAddress,
    #[serde(with = "ml_e_key_serde")]
    encapsulation_key: EncapsulationKey<MlKem1024>,
}

impl Contact {
    pub fn new(
        user_id: Uuid,
        email: EmailAddress,
        encapsulation_key: EncapsulationKey<MlKem1024>,
    ) -> Self {
        Self {
            user_id,
            email,
            encapsulation_key,
        }
    }

    pub fn user_id(&self) -> Uuid {
        self.user_id
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }

    pub fn encapsulation_key(&self) -> &EncapsulationKey<MlKem1024> {
        &self.encapsulation_key
    }
}

impl Borrow<EmailAddress> for Contact {
    fn borrow(&self) -> &EmailAddress {
        &self.email
    }
}

impl Hash for Contact {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.email.hash(state);
    }
}

impl PartialEq for Contact {
    fn eq(&self, other: &Self) -> bool {
        self.email == other.email
    }
}

impl Eq for Contact {}

#[derive(Clone, Default)]
pub struct Contacts(Arc<Mutex<HashSet<Contact>>>);

impl Contacts {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get_contact(
        &self,
        email: &EmailAddress,
    ) -> Option<Contact> {
        self.0.lock().await.get(email).cloned()
    }

    pub async fn insert_contact(&self, contact: Contact) {
        self.0.lock().await.replace(contact);
    }

    pub async fn clear_contacts(&self) {
        self.0.lock().await.clear();
    }
}
