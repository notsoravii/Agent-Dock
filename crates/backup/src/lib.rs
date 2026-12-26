//! The only code that changes files. Every modification is a [`Plan`]: built,
//! previewed, confirmed by the caller, then applied as one transaction with a
//! backup taken first and everything undone if any step fails.

mod diff;
mod fsops;
mod plan;
mod snapshot;

pub use diff::{Line, LineKind};
pub use fsops::{TreeFile, can_link, hash_tree, read_tree};
pub use plan::{Change, Outcome, Plan};
pub use snapshot::{
    Entry, Manifest, Request, Selection, What, create, delete, list, load, plan_restore, select, verify,
};

use agentdock_core::Env;
use agentdock_credentials::SecretStore;
use agentdock_storage::Store;

/// What an operation needs besides the plan itself.
pub struct Ctx<'a> {
    pub env: &'a Env,
    pub store: &'a Store,
    pub secrets: &'a dyn SecretStore,
}

#[cfg(test)]
mod tests;
