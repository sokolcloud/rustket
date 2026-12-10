use serde::{Deserialize, Serialize};

use super::{UserRef, lenient};
use crate::RcDate;

/// `IReadReceiptWithUser` (`chat.getMessageReadReceipts`), gated under
/// `bound::READ_RECEIPT`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct ReadReceipt {
    #[serde(rename = "_id")]
    pub id: String,
    pub room_id: String,
    pub user_id: String,
    pub message_id: String,
    #[serde(
        deserialize_with = "lenient::opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub ts: Option<RcDate>,
    #[serde(
        deserialize_with = "lenient::opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub user: Option<UserRef>,
}

gated_model!(ReadReceipt, crate::bound::READ_RECEIPT);
