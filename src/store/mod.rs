//! What outlives the app: pager, run as a command, and the files of the person.

#[expect(dead_code, reason = "signs approvals once pager can verify them")]
pub mod approval;
pub mod files;
pub mod instance;
pub mod outbox;
pub mod pager;
pub mod record;
pub mod text_size;
