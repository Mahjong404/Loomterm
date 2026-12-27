//! A durable redo record covers both documents. No provider or probe can
//! publish the destination between renames. Owner enrollment is tied to the
//! source, never copied forward and never removed at the old path.
use super::{
    Environment, JOURNAL, Layout, META, Result, WORKSPACE,
    atomic::{self, Document, JSON_LIMIT, document},
    fault,
    paths::{self, Writer},
};
use loom_core::{FileCommitHeader, Workspace};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

const OWNER: &str = ".owner.json";
const LIMIT: usize = 2 * JSON_LIMIT + 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Transaction {
    before: Option<[FileCommitHeader; 2]>,
    env: Document<Environment>,
    layout: Document<Layout>,
    owner_hash: Option<[u8; 32]>,
}

fn owner_hash(root: &Path) -> Result<Option<[u8; 32]>> {
    Ok(atomic::bytes(&root.join(OWNER), 1024 * 1024)?.map(|b| Sha256::digest(b).into()))
}

impl Transaction {
    pub fn begin(
        writer: &Writer,
        copied: Option<(&Document<Environment>, &Document<Layout>)>,
    ) -> Result<Self> {
        let before = copied.map(|(env, layout)| [env.header.clone(), layout.header.clone()]);
        let owner_hash = if copied.is_some() {
            owner_hash(&writer.root)?
        } else {
            None
        };
        let id = Uuid::new_v4().to_string();
        let env = atomic::next(
            before.as_ref().map(|b| &b[0]),
            &id,
            Environment {
                identity: paths::identity(&writer.root, id.clone())?,
                host_id: Uuid::new_v4().to_string(),
                credential_refs: Vec::new(),
            },
        )?;
        let layout = atomic::next(
            before.as_ref().map(|b| &b[1]),
            &id,
            Layout {
                workspace: copied.map_or_else(Workspace::default, |(_, layout)| {
                    layout.value.workspace.clone()
                }),
                running_instance: None,
            },
        )?;
        let transaction = Self {
            before,
            env,
            layout,
            owner_hash,
        };
        let data = serde_json::to_vec(&transaction).map_err(|_| fault("invalid_journal"))?;
        if data.len() > LIMIT {
            return Err(fault("journal_too_large"));
        }
        atomic::replace(writer, JOURNAL, &data, true, |_| Ok(()))?;
        Ok(transaction)
    }

    pub fn recover(writer: &Writer) -> Result<()> {
        if let Some(transaction) = atomic::decode::<Self>(&writer.root.join(JOURNAL), LIMIT)? {
            transaction.finish(writer)?;
        }
        Ok(())
    }

    pub fn finish(&self, writer: &Writer) -> Result<()> {
        let root = &writer.root;
        let id = &self.env.header.env_id;
        if self.env.value.identity.last_known_path != *root
            || self.env.value.identity.env_id != *id
            || self.layout.header.env_id != *id
            || !self.env.value.credential_refs.is_empty()
            || self.layout.value.running_instance.is_some()
            || Uuid::parse_str(id).is_err()
            || Uuid::parse_str(&self.env.value.host_id).is_err()
            || self.layout.value.workspace.validate().is_err()
            || self
                .before
                .as_ref()
                .is_some_and(|b| b[0].env_id != b[1].env_id || b[0].env_id == *id)
        {
            return Err(fault("journal_identity_mismatch"));
        }
        let env = document::<Environment>(root, META)?;
        let layout = document::<Layout>(root, WORKSPACE)?;
        // A matching post-commit header is only a completed step if the
        // payload also matches. In particular, never publish copied grants.
        if env.as_ref().is_some_and(|d| {
            d.value.identity.env_id != d.header.env_id
                || (d.header == self.env.header && d.value != self.env.value)
        }) || layout.as_ref().is_some_and(|d| {
            d.value.workspace != self.layout.value.workspace
                || (d.header == self.layout.header && d.value != self.layout.value)
        }) {
            return Err(fault("journal_payload_conflict"));
        }
        let current = [env.map(|d| d.header), layout.map(|d| d.header)];
        let next = [&self.env.header, &self.layout.header];
        let previous = |n: usize| self.before.as_ref().map(|p| &p[n]);
        // Verify *both* expected states before mutating either. A third
        // state indicates independent changes and must not be overwritten.
        for n in 0..2 {
            if next[n].schema_version != 1
                || Uuid::parse_str(&next[n].write_nonce).is_err()
                || Some(next[n].file_epoch)
                    != previous(n).map_or(0, |h| h.file_epoch).checked_add(1)
                || (current[n].as_ref() != previous(n) && current[n].as_ref() != Some(next[n]))
            {
                return Err(fault("journal_commit_conflict"));
            }
        }
        if self.before.is_some()
            && let Some(hash) = owner_hash(root)?
        {
            if Some(hash) != self.owner_hash {
                return Err(fault("owner_enrollment_changed"));
            }
            atomic::remove(writer, OWNER)?;
        }
        if current[0].as_ref() != Some(next[0]) {
            atomic::commit(writer, META, previous(0), &self.env)?;
        }
        if current[1].as_ref() != Some(next[1]) {
            atomic::commit(writer, WORKSPACE, previous(1), &self.layout)?;
        }
        atomic::remove(writer, JOURNAL)
    }

    #[cfg(test)]
    pub fn interrupt_after_metadata(&self, writer: &Writer) -> Result<()> {
        atomic::commit(writer, META, self.before.as_ref().map(|p| &p[0]), &self.env)
    }
}
