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

/// Why CSPR.cloud cannot collect the signatures of a transaction of an account in `state` that
/// needs `threshold`, or `None` when it can.
///
/// CSPR.cloud sends an awaiting transaction to the network as soon as its approvals reach the
/// account's `deployment` threshold: that is what the node needs to accept it. It cannot know
/// that the session changes keys or thresholds and needs `key_management` to execute. When the
/// threshold is above `deployment`, the transaction is sent once the signatures reach
/// `deployment` (at creation, or when a co-signer adds an approval) and fails, the payment
/// charged. So an account change goes through CSPR.cloud only when
/// `key_management == deployment`.
pub fn cspr_cloud_sends_early(state: &AccountState, threshold: u8) -> Option<String> {
    (threshold > state.deployment).then(|| {
        format!(
            "it sends a transaction as soon as its signatures reach the account's deployment \
             threshold ({}), and this one needs {threshold}: the node would execute it with too \
             few signatures and it would fail, the payment charged",
            state.deployment
        )
    })
}

/// Whether an approval that brings the signers' weight to `after` makes CSPR.cloud send a
/// transaction that needs `threshold` before it can execute: `after` reaches `deployment`
/// but not `threshold`. Below `deployment` CSPR.cloud keeps waiting; at `threshold` the
/// transaction is complete.
pub fn approval_sends_early(state: &AccountState, threshold: u8, after: u8) -> bool {
    after >= state.deployment && after < threshold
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
    fn cspr_cloud_takes_an_account_change_only_when_key_management_equals_deployment() {
        let state = state();
        assert!(cspr_cloud_sends_early(&state, state.deployment).is_none());
        assert!(cspr_cloud_sends_early(&state, state.key_management)
            .unwrap()
            .contains("deployment threshold (2), and this one needs 3"));
        let equal = AccountState {
            key_management: 2,
            ..state
        };
        assert!(cspr_cloud_sends_early(&equal, equal.key_management).is_none());
    }

    /// CSPR.cloud as a model: it sends the transaction once the approvals reach `deployment`.
    /// For every account of three keys with weights 1..=3 and every valid pair of thresholds,
    /// every creator below `key_management` and every order of the co-signers, the rules of
    /// `account` (no CSPR.cloud when `cspr_cloud_sends_early`) and of `tx sign` (no approval
    /// that `approval_sends_early`) never let it send an account change with less weight than
    /// `key_management`.
    #[test]
    fn cspr_cloud_never_sends_an_account_change_with_too_few_signatures() {
        let orders = [[1, 2], [2, 1]];
        let mut completed = 0;
        let mut refused_at_creation = 0;
        for w0 in 1..=3u8 {
            for w1 in 1..=3u8 {
                for w2 in 1..=3u8 {
                    let weights = [w0, w1, w2];
                    let total = w0 + w1 + w2;
                    for deployment in 1..=total {
                        for key_management in deployment..=total {
                            let state = AccountState {
                                associated_keys: BTreeMap::from([
                                    (key(0), w0),
                                    (key(1), w1),
                                    (key(2), w2),
                                ]),
                                deployment,
                                key_management,
                            };
                            for creator in 0..3 {
                                let Signing::WithOthers { .. } =
                                    signing(&state, &key(creator as u8), key_management)
                                else {
                                    continue;
                                };
                                if cspr_cloud_sends_early(&state, key_management).is_some() {
                                    refused_at_creation += 1;
                                    continue;
                                }
                                // Created with the creator's approval: CSPR.cloud must not
                                // send it yet.
                                let weight = weights[creator];
                                assert!(weight < deployment, "{state:?} sent at creation");
                                for order in orders {
                                    let mut weight_now = weight;
                                    for other in order {
                                        let cosigner = (creator + other) % 3;
                                        let after = weight_now + weights[cosigner];
                                        if approval_sends_early(&state, key_management, after) {
                                            continue;
                                        }
                                        weight_now = after;
                                        if weight_now >= deployment {
                                            assert!(
                                                weight_now >= key_management,
                                                "{state:?} sent with {weight_now}"
                                            );
                                            completed += 1;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Both paths are exercised.
        assert!(completed > 0 && refused_at_creation > 0);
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
