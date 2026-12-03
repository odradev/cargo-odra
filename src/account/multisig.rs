//! Transactions that need the signatures of several associated keys: deciding when a change
//! needs them, where the transaction waits for them (CSPR.cloud or a file), and reading a
//! transaction back from either.

use std::{fmt, path::PathBuf, str::FromStr};

use casper_types::{
    account::AccountHash,
    Digest,
    InitiatorAddr,
    TimeDiff,
    Transaction,
    TransactionHash,
};
use odra_casper_account_manager::AccountState;
use odra_casper_signing::cspr_cloud::CsprCloudTransport;

use super::config::NetworkConfig;
use crate::errors::Error;

/// The TTL of a transaction that waits for other signatures when the node does not tell its
/// `transactions.max_ttl` (the Casper 2.x value).
pub const DEFAULT_MAX_TTL: TimeDiff = TimeDiff::from_seconds(2 * 60 * 60);

/// How the signer's key can authorize a transaction of the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signing {
    /// Its weight reaches the threshold: it signs and sends alone.
    Alone,
    /// It is an associated key below the threshold: the others must add `missing` weight.
    WithOthers { weight: u8, missing: u8 },
    /// It is not an associated key: its signature would make the node reject the transaction.
    NotAssociated,
}

/// How `signer` can authorize a transaction of an account in `state` that needs `threshold`.
pub fn signing(state: &AccountState, signer: &AccountHash, threshold: u8) -> Signing {
    match state.associated_keys.get(signer) {
        None => Signing::NotAssociated,
        Some(&weight) if weight >= threshold => Signing::Alone,
        Some(&weight) => Signing::WithOthers {
            weight,
            missing: threshold - weight,
        },
    }
}

/// A transaction named on the command line: a file of the offline flow, or the hash of an
/// awaiting transaction on CSPR.cloud (`<hex>` for a TransactionV1, `deploy-<hex>` for a
/// legacy Deploy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxRef {
    File(PathBuf),
    Hash(TransactionHash),
}

impl FromStr for TxRef {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let path = PathBuf::from(input);
        if path.is_file() {
            return Ok(TxRef::File(path));
        }
        let (deploy, hex) = match input.strip_prefix("deploy-") {
            Some(hex) => (true, hex),
            None => (false, input),
        };
        let digest = (hex.len() == 64)
            .then(|| Digest::from_hex(hex).ok())
            .flatten()
            .ok_or_else(|| {
                format!(
                    "'{input}' is neither a transaction file nor a transaction hash (64 hex \
                     characters, deploy-<hex> for a legacy Deploy)"
                )
            })?;
        Ok(TxRef::Hash(if deploy {
            TransactionHash::Deploy(digest.into())
        } else {
            TransactionHash::V1(digest.into())
        }))
    }
}

impl fmt::Display for TxRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TxRef::File(path) => write!(f, "{}", path.display()),
            TxRef::Hash(hash) => write!(f, "{}", hash_hex(hash)),
        }
    }
}

/// The full hash in hex, as explorers and CSPR.cloud show it.
pub fn hash_hex(hash: &TransactionHash) -> String {
    match hash {
        TransactionHash::V1(hash) => format!("{:?}", hash.inner()),
        TransactionHash::Deploy(hash) => format!("deploy-{:?}", hash.inner()),
    }
}

/// The account a transaction runs as.
pub fn initiator_account(transaction: &Transaction) -> AccountHash {
    match transaction.initiator_addr() {
        InitiatorAddr::PublicKey(public_key) => public_key.to_account_hash(),
        InitiatorAddr::AccountHash(account_hash) => account_hash,
    }
}

/// The CSPR.cloud transport of `chain_name`, with the token of `network`
/// (`CSPR_CLOUD_AUTH_TOKEN`).
pub fn cspr_cloud(network: &NetworkConfig, chain_name: &str) -> Result<CsprCloudTransport, Error> {
    let token = network.auth_token.clone().ok_or_else(|| {
        Error::MissingAccountConfig(
            "CSPR_CLOUD_AUTH_TOKEN to collect the signatures on CSPR.cloud, or --offline <dir> \
             to pass a transaction file around"
                .to_string(),
        )
    })?;
    CsprCloudTransport::for_chain(chain_name, token)
        .map_err(|error| Error::Transaction(error.to_string()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn key(n: u8) -> AccountHash {
        AccountHash::new([n; 32])
    }

    fn state() -> AccountState {
        AccountState {
            associated_keys: BTreeMap::from([(key(1), 1), (key(2), 1), (key(3), 2)]),
            deployment: 2,
            key_management: 3,
        }
    }

    #[test]
    fn chooses_the_multisig_path_from_the_account_state() {
        let state = state();
        assert_eq!(signing(&state, &key(3), state.deployment), Signing::Alone);
        assert_eq!(
            signing(&state, &key(3), state.key_management),
            Signing::WithOthers {
                weight: 2,
                missing: 1
            }
        );
        assert_eq!(
            signing(&state, &key(1), state.key_management),
            Signing::WithOthers {
                weight: 1,
                missing: 2
            }
        );
        // A key the account does not know must not sign at all.
        assert_eq!(
            signing(&state, &key(9), state.key_management),
            Signing::NotAssociated
        );
    }

    #[test]
    fn reads_hashes_and_files() {
        let hex = "ab".repeat(32);
        let digest = Digest::from_hex(&hex).unwrap();
        assert_eq!(
            hex.parse::<TxRef>().unwrap(),
            TxRef::Hash(TransactionHash::V1(digest.into()))
        );
        assert_eq!(
            format!("deploy-{hex}").parse::<TxRef>().unwrap(),
            TxRef::Hash(TransactionHash::Deploy(digest.into()))
        );
        assert_eq!(hex.parse::<TxRef>().unwrap().to_string(), hex);

        let file =
            std::env::temp_dir().join(format!("cargo-odra-txref-{}.json", std::process::id()));
        std::fs::write(&file, "{}").unwrap();
        assert_eq!(
            file.to_str().unwrap().parse::<TxRef>().unwrap(),
            TxRef::File(file.clone())
        );
        std::fs::remove_file(&file).unwrap();

        for bad in [
            "ab",
            "not-a-file.json",
            &format!("{hex}00"),
            &"zz".repeat(32),
        ] {
            assert!(bad.parse::<TxRef>().is_err(), "{bad}");
        }
    }
}
