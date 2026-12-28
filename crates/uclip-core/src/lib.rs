//! Application use cases without a WebView or operating-system integration.
pub mod archive;
mod collections;
mod contracts;
mod desktop;
pub mod extensions;
mod history;
mod image_insights;
mod keyboard;
pub mod mobile;
mod replica;
mod service;
mod storage;
pub mod workflow;

pub use contracts::*;
pub use desktop::{AuxiliaryWindow, AuxiliaryWindowSize, WindowPlacement};
pub use history::{
    pattern as history_pattern, ClipPayload, HistoryContentFormat, HistoryFilter,
    HistoryMatchField, QuickPasteCursor, QuickPastePage, QuickPasteSlot, MAX_HISTORY_ITEMS,
    MAX_HISTORY_ITEMS_PER_TAB, MAX_IMAGE_PIXELS, MAX_TEXT_BYTES,
};
pub use image_insights::{ImageCriteria, ImageInsight};
pub use keyboard::*;
pub use replica::{
    replica_paste_time_ceiling, validate_replica_paste_order, FileReplacement, FileTicket,
    RemoteFileRecord, ReplicaApply, ReplicaBody, ReplicaEntry, ReplicaId, ReplicaPasteOrder,
    ReplicaStamp, ReplicaType,
};
pub use service::CoreService;
pub use storage::{Storage, SCHEMA_VERSION};
