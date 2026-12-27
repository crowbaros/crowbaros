use super::transport::{Key, create_identity, decode, public_key};
use super::{Failure, Result};
use crowbar_protocol::lever::{FleetMachine, FleetPair, FleetReply, SecretValue};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::Zeroizing;

const FILE: &str = "fleet-v1.json";
const MAX_BYTES: u64 = 128 * 1024;
const MAX_PEERS: usize = 128;

pub(super) struct Trust {
    root: PathBuf,
    writing: Mutex<()>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    local: FleetMachine,
    private: SecretValue,
    pairs: Vec<FleetPair>,
}

pub(super) fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.trim() == name
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
}

impl Saved {
    fn key(&self) -> Result<Key> {
        let key = decode(self.private.as_str()).map_err(|_| Failure::Storage)?;
        if public_key(&key)? != self.local.id || !valid_name(&self.local.name) || self.pairs.len() > MAX_PEERS {
            return Err(Failure::Storage);
        }
        let mut known = HashSet::new();
        for pair in &self.pairs {
            if pair.local != self.local
                || pair.peer.id == self.local.id
                || !known.insert(&pair.peer.id)
                || !valid_name(&pair.peer.name)
                || decode(&pair.peer.id.0).is_err()
                || decode(&pair.pairing).is_err()
            {
                return Err(Failure::Storage);
            }
        }
        Ok(key)
    }
}

impl Trust {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            writing: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<Option<Saved>> {
        let (file, meta) = match crowbar_fs::open_regular_beneath_nofollow(&self.root, Path::new(FILE), Some(MAX_BYTES))
        {
            Ok(found) => found,
            Err(crowbar_fs::ReadError::NotFound(_)) => return Ok(None),
            Err(_) => return Err(Failure::Storage),
        };
        if meta.uid() != crowbar_ipc::current_euid() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(Failure::Storage);
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Storage)?;
        if bytes.len() as u64 != meta.len() {
            return Err(Failure::Storage);
        }
        let saved: Saved = serde_json::from_slice(&bytes).map_err(|_| Failure::Storage)?;
        saved.key()?;
        Ok(Some(saved))
    }

    fn write(&self, saved: &Saved) -> Result<()> {
        saved.key()?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_BYTES as usize));
        serde_json::to_writer(&mut *bytes, saved).map_err(|_| Failure::Storage)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Failure::Storage);
        }
        crowbar_fs::write_private_atomic(&self.root.join(FILE), &bytes).map_err(|_| Failure::Storage)
    }

    pub(super) fn list(&self) -> Result<FleetReply> {
        let _guard = self.writing.lock().map_err(|_| Failure::Storage)?;
        Ok(match self.read()? {
            None => FleetReply::List {
                local: None,
                pairs: Vec::new(),
            },
            Some(saved) => FleetReply::List {
                local: Some(saved.local),
                pairs: saved.pairs,
            },
        })
    }

    pub(super) fn identity(&self, name: String) -> Result<(FleetMachine, Key)> {
        if !valid_name(&name) {
            return Err(Failure::Name);
        }
        let _guard = self.writing.lock().map_err(|_| Failure::Storage)?;
        let saved = match self.read()? {
            Some(saved) if saved.local.name == name => saved,
            Some(_) => return Err(Failure::Identity),
            None => {
                let (id, private) = create_identity()?;
                let saved = Saved {
                    local: FleetMachine { id, name },
                    private,
                    pairs: Vec::new(),
                };
                self.write(&saved)?;
                saved
            }
        };
        let key = saved.key()?;
        Ok((saved.local, key))
    }

    pub(super) fn remember(&self, pair: &FleetPair) -> Result<()> {
        let _guard = self.writing.lock().map_err(|_| Failure::Storage)?;
        let mut saved = self.read()?.ok_or(Failure::Storage)?;
        if saved.pairs.iter().any(|p| p.peer.id == pair.peer.id) {
            return Err(Failure::AlreadyPaired);
        }
        if saved.pairs.len() >= MAX_PEERS {
            return Err(Failure::PairingLimit);
        }
        saved.pairs.push(pair.clone());
        self.write(&saved)
    }

    pub(super) fn key_for(&self, pair: &FleetPair) -> Result<Key> {
        let _guard = self.writing.lock().map_err(|_| Failure::Storage)?;
        self.read()?
            .filter(|saved| saved.pairs.contains(pair))
            .ok_or(Failure::Unpaired)?
            .key()
    }

    pub(super) fn revoke(&self, pair: &FleetPair) -> Result<()> {
        let _guard = self.writing.lock().map_err(|_| Failure::Storage)?;
        let mut saved = self.read()?.ok_or(Failure::Unpaired)?;
        let index = saved
            .pairs
            .iter()
            .position(|old| old == pair)
            .ok_or(Failure::Unpaired)?;
        saved.pairs.remove(index);
        self.write(&saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn a_full_pairing_list_requires_removal_before_another_machine_can_join() {
        let directory = tempfile::tempdir().unwrap();
        let trust = Trust::new(directory.path().to_owned());
        let (local, _) = trust.identity("Writer".into()).unwrap();
        let pair = |n| {
            let id = super::super::transport::encode(&[n; 32]);
            FleetPair {
                local: local.clone(),
                peer: FleetMachine {
                    id: crowbar_protocol::lever::MachineId(id.clone()),
                    name: format!("Reader {n}"),
                },
                pairing: id,
            }
        };
        let mut saved = trust.read().unwrap().unwrap();
        saved.pairs = (0..u8::try_from(MAX_PEERS).unwrap()).map(pair).collect();
        trust.write(&saved).unwrap();
        let next = pair(u8::MAX);
        assert_eq!(trust.remember(&next), Err(Failure::PairingLimit));
        trust.revoke(&pair(0)).unwrap();
        trust.remember(&next).unwrap();
        assert!(trust.key_for(&next).is_ok());
    }

    #[test]
    fn unreadable_replaced_or_public_trust_is_never_taken_for_a_new_identity() {
        let directory = tempfile::tempdir().unwrap();
        let trust = Trust::new(directory.path().to_owned());
        let (local, _) = trust.identity("Reader".into()).unwrap();
        let path = directory.path().join(FILE);
        let copy = directory.path().join("copy");
        fs::rename(&path, &copy).unwrap();
        symlink(&copy, &path).unwrap();
        assert!(matches!(trust.identity("Reader".into()), Err(Failure::Storage)));
        fs::remove_file(&path).unwrap();
        fs::rename(&copy, &path).unwrap();
        fs::hard_link(&path, &copy).unwrap();
        assert_eq!(trust.list(), Err(Failure::Storage));
        fs::remove_file(&copy).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(trust.list(), Err(Failure::Storage));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(trust.identity("Reader".into()).unwrap().0, local);
        let mut saved = trust.read().unwrap().unwrap();
        saved.local.id = create_identity().unwrap().0;
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(matches!(trust.identity("Reader".into()), Err(Failure::Storage)));
        fs::write(&path, b"{}").unwrap();
        assert_eq!(trust.list(), Err(Failure::Storage));
    }
}
