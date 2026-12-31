use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Serialize;
use sha2::{Digest, Sha256};

const PAIR_WINDOW: Duration = Duration::from_secs(120);
pub(crate) const COOKIE: &str = "__Host-mirrors";
pub(crate) const COOKIE_AGE: u64 = 30 * 24 * 60 * 60;

#[derive(Clone, Serialize)]
pub struct PairingRequest {
    pub code: String,
}

struct Invitation {
    token: String,
    expires: Instant,
}

struct Claim {
    ticket: String,
    code: String,
    expires: Instant,
    approved: bool,
}

pub(crate) enum Finish {
    Pending,
    Approved(String),
    Expired,
}

pub(crate) struct Pairing {
    file: PathBuf,
    devices: BTreeMap<String, String>,
    invite: Option<Invitation>,
    claim: Option<Claim>,
}

fn random() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn digest(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

impl Pairing {
    pub fn load(file: &Path) -> io::Result<Self> {
        let devices = match std::fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            file: file.into(),
            devices,
            invite: None,
            claim: None,
        })
    }

    fn save(&mut self, devices: BTreeMap<String, String>) -> io::Result<()> {
        let parent = self
            .file
            .parent()
            .ok_or_else(|| io::Error::other("Missing state directory"))?;
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file_mut(), &devices)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(&self.file)?;
        self.devices = devices;
        Ok(())
    }

    pub fn invite(&mut self, now: Instant) -> io::Result<String> {
        let token = random()?;
        self.invite = Some(Invitation {
            token: token.clone(),
            expires: now + PAIR_WINDOW,
        });
        self.claim = None;
        Ok(token)
    }

    pub fn claim(&mut self, token: &str, now: Instant) -> io::Result<Option<(String, String)>> {
        if !self
            .invite
            .as_ref()
            .is_some_and(|invite| invite.expires > now && invite.token == token)
        {
            return Ok(None);
        }
        let ticket = random()?;
        let mut bytes = [0; 4];
        getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        let code = format!("{:06}", u32::from_le_bytes(bytes) % 1_000_000);
        self.invite = None;
        self.claim = Some(Claim {
            ticket: ticket.clone(),
            code: code.clone(),
            expires: now + PAIR_WINDOW,
            approved: false,
        });
        Ok(Some((ticket, code)))
    }

    pub fn pending(&self, now: Instant) -> Option<PairingRequest> {
        self.claim
            .as_ref()
            .filter(|claim| claim.expires > now && !claim.approved)
            .map(|claim| PairingRequest {
                code: claim.code.clone(),
            })
    }

    pub fn decide(&mut self, code: &str, allow: bool, now: Instant) -> bool {
        let Some(claim) = self
            .claim
            .as_mut()
            .filter(|claim| claim.expires > now && claim.code == code && !claim.approved)
        else {
            return false;
        };
        if allow {
            claim.approved = true;
        } else {
            self.claim = None;
        }
        true
    }

    pub fn finish(&mut self, ticket: &str, now: Instant) -> io::Result<Finish> {
        let Some(claim) = self
            .claim
            .as_ref()
            .filter(|claim| claim.expires > now && claim.ticket == ticket)
        else {
            return Ok(Finish::Expired);
        };
        if !claim.approved {
            return Ok(Finish::Pending);
        }
        let token = random()?;
        let id = random()?;
        let mut devices = self.devices.clone();
        devices.insert(id, digest(&token));
        self.save(devices)?;
        self.claim = None;
        Ok(Finish::Approved(token))
    }

    pub fn authorized(&self, token: &str) -> bool {
        let hash = digest(token);
        self.devices.values().any(|device| *device == hash)
    }

    pub fn devices(&self) -> Vec<String> {
        self.devices.keys().cloned().collect()
    }

    pub fn revoke(&mut self, id: &str) -> io::Result<()> {
        let mut devices = self.devices.clone();
        devices.remove(id);
        self.save(devices)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invitations_and_claims_expire_and_are_consumed_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = Pairing::load(&dir.path().join("devices.json")).unwrap();
        let now = Instant::now();
        let expired = state.invite(now).unwrap();
        assert!(state.claim(&expired, now + PAIR_WINDOW).unwrap().is_none());
        let invite = state.invite(now).unwrap();
        let (ticket, code) = state.claim(&invite, now).unwrap().unwrap();
        assert!(state.claim(&invite, now).unwrap().is_none());
        assert!(state.pending(now).is_some());
        assert!(matches!(
            state.finish(&ticket, now).unwrap(),
            Finish::Pending
        ));
        assert!(!state.decide(&code, true, now + PAIR_WINDOW));
        assert!(matches!(
            state.finish(&ticket, now + PAIR_WINDOW).unwrap(),
            Finish::Expired
        ));
    }
}
