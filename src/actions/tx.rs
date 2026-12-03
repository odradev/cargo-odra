//! `cargo odra tx`: the co-signers' side of a transaction that several associated keys sign.
//!
//! A transaction is a file (the offline flow) or the hash of an awaiting transaction on
//! CSPR.cloud. Whatever comes from either is checked here: its hash, every signature, and, for
//! an account manager transaction, the change it makes, decoded from its own arguments.

use std::{
    collections::BTreeSet,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    time::Duration,
};

use casper_types::{account::AccountHash, PublicKey, Timestamp, Transaction};
use odra_casper_account_manager::{plan, AccountState};
use odra_casper_signing::{
    cspr_cloud::CsprCloudTransport,
    decode_account_change,
    inspect,
    merge as merge_approvals,
    read_transaction,
    sign as sign_transaction,
    write_transaction,
    SignatureString,
    SigningTransport,
    Status,
};

use crate::{
    account::{
        account_state,
        config::{Env, Overrides},
        multisig::{self, initiator_account, Signing, TxRef},
        render,
        rpc::RpcClient,
    },
    actions::account::{load_secret_key, wait_for},
    errors::Error,
    log,
};

/// Where a transaction was read from, and where its signatures go.
enum Source {
    File(PathBuf),
    Cloud(CsprCloudTransport),
}

fn signing_error(error: odra_casper_signing::Error) -> Error {
    Error::Transaction(error.to_string())
}

/// Reads the transaction from its file or from CSPR.cloud.
fn load(tx: &TxRef, env: &Env, overrides: &Overrides) -> Result<(Transaction, Source), Error> {
    match tx {
        TxRef::File(path) => Ok((
            read_transaction(path).map_err(signing_error)?,
            Source::File(path.clone()),
        )),
        TxRef::Hash(hash) => {
            let transport =
                multisig::cspr_cloud(&env.network(overrides)?, &env.chain_name(overrides)?)?;
            let transaction = transport.fetch(hash).map_err(signing_error)?;
            Ok((transaction, Source::Cloud(transport)))
        }
    }
}

/// What the transaction does to its account (for an account manager transaction) and who
/// signed it.
fn describe(transaction: &Transaction, state: &AccountState, own_keys: &BTreeSet<AccountHash>) {
    let account = initiator_account(transaction);
    println!("Account {}", account.to_formatted_string());
    match decode_account_change(transaction) {
        Some(change) => match plan(state, &change, own_keys) {
            Ok(plan) => print!("{}", render::diff(&plan.before, &plan.after, own_keys)),
            Err(error) => log::warn(format!(
                "the change no longer applies to the account: {}",
                render::validation_error(&error)
            )),
        },
        None => println!("Not an account manager transaction: it does not change the keys."),
    }
    print!(
        "{}",
        render::inspection(&inspect(transaction, state, Timestamp::now()))
    );
}

/// `cargo odra tx sign`: shows the transaction, asks, and adds the signature of the configured
/// key, on CSPR.cloud or to the file. Refuses a key that is not an associated key of the
/// account, since its signature would make the node reject the transaction.
pub fn sign(tx: TxRef, overrides: &Overrides, yes: bool) -> Result<(), Error> {
    let env = Env::load();
    let client = RpcClient::new(env.network(overrides)?);
    let (transaction, source) = load(&tx, &env, overrides)?;
    let secret_key_path = env.secret_key(overrides).ok_or_else(|| {
        Error::MissingAccountConfig("--secret-key or ODRA_CASPER_LIVENET_SECRET_KEY_PATH".into())
    })?;
    let secret_key = load_secret_key(&secret_key_path)?;
    let signer = PublicKey::from(&secret_key).to_account_hash();
    let account = initiator_account(&transaction);
    let state = account_state(&client.account(account)?);
    let own_keys: BTreeSet<_> = [signer].into_iter().collect();
    describe(&transaction, &state, &own_keys);

    if multisig::signing(&state, &signer, 0) == Signing::NotAssociated {
        return Err(Error::Transaction(format!(
            "your key {} is not an associated key of account {}: its signature would make the \
             node reject the transaction. Not signed.",
            signer.to_formatted_string(),
            account.to_formatted_string()
        )));
    }
    if inspect(&transaction, &state, Timestamp::now()).status == Status::Expired {
        return Err(Error::Transaction(
            "the transaction has expired; nothing to sign".to_string(),
        ));
    }
    if transaction.signers().contains(&signer) {
        log::info("Your key has signed this transaction already.");
        return Ok(());
    }
    render::ask(
        "Sign this transaction?",
        yes,
        io::stdin().is_terminal(),
        &mut io::stdin().lock(),
        &mut io::stdout(),
    )?;

    let hash = transaction.hash();
    let approval = sign_transaction(&transaction, &secret_key);
    let signed = merge_approvals(transaction, [approval.clone()]).map_err(signing_error)?;
    match &source {
        Source::Cloud(transport) => transport
            .add_approval(&hash, approval.clone())
            .map_err(signing_error)?,
        Source::File(path) => write_transaction(path, &signed).map_err(signing_error)?,
    }
    let line = SignatureString::new(hash, approval).map_err(signing_error)?;
    println!("Your signature: {line}");
    let after = inspect(&signed, &state, Timestamp::now());
    print!("{}", render::inspection(&after));
    match (&source, &after.status) {
        (Source::Cloud(_), Status::Ready) => {
            log::info("Signed on CSPR.cloud; with this weight it sends the transaction now.")
        }
        (Source::Cloud(_), _) => log::info("Signed on CSPR.cloud."),
        (Source::File(path), Status::Ready) => log::info(format!(
            "Signed {}. It is ready: `cargo odra tx send {}`, or send the odra-sig line above to \
             whoever holds the file.",
            path.display(),
            path.display()
        )),
        (Source::File(path), _) => log::info(format!(
            "Signed {}. Pass it on, or send the odra-sig line above to whoever holds the file.",
            path.display()
        )),
    }
    Ok(())
}

/// `cargo odra tx status`: who signed, what is missing, and whether the node executed it.
pub fn status(tx: TxRef, overrides: &Overrides) -> Result<(), Error> {
    let env = Env::load();
    let client = RpcClient::new(env.network(overrides)?);
    let (transaction, _) = load(&tx, &env, overrides)?;
    let account = initiator_account(&transaction);
    let state = account_state(&client.account(account)?);
    describe(&transaction, &state, &BTreeSet::new());
    match client.execution_result(transaction.hash()) {
        Ok(Some(result)) => match result.error_message {
            None => println!("Executed"),
            Some(message) => println!("Failed      {}", render::execution_error(&message)),
        },
        Ok(None) | Err(Error::Rpc(_)) => println!("Not executed (the node does not have it yet)"),
        Err(error) => return Err(error),
    }
    Ok(())
}

/// `cargo odra tx merge`: adds signatures, given as odra-sig lines or as files of the same
/// transaction signed by others, and writes the result. Every signature is checked.
pub fn merge(file: &Path, signatures: &[String], output: &Path) -> Result<(), Error> {
    let transaction = read_transaction(file).map_err(signing_error)?;
    let hash = transaction.hash();
    let mut approvals = Vec::new();
    for input in signatures {
        if Path::new(input).is_file() {
            let other = read_transaction(Path::new(input)).map_err(signing_error)?;
            if other.hash() != hash {
                return Err(Error::Transaction(format!(
                    "{input} is another transaction ({}), not {}",
                    multisig::hash_hex(&other.hash()),
                    multisig::hash_hex(&hash)
                )));
            }
            approvals.extend(other.approvals());
        } else {
            let line: SignatureString = input.trim().parse().map_err(signing_error)?;
            approvals.push(line.approval_for(&transaction).map_err(signing_error)?);
        }
    }
    let merged = merge_approvals(transaction, approvals).map_err(signing_error)?;
    write_transaction(output, &merged).map_err(signing_error)?;
    log::info(format!(
        "Wrote {} with {} signature(s). `cargo odra tx status {}` shows whether they are enough.",
        output.display(),
        merged.approvals().len(),
        output.display()
    ));
    Ok(())
}

/// `cargo odra tx send`: sends a transaction whose signatures reach the threshold and waits for
/// its execution.
pub fn send(tx: TxRef, overrides: &Overrides, timeout: Duration) -> Result<(), Error> {
    let env = Env::load();
    let client = RpcClient::new(env.network(overrides)?);
    let (transaction, source) = load(&tx, &env, overrides)?;
    let account = initiator_account(&transaction);
    let state = account_state(&client.account(account)?);
    let inspection = inspect(&transaction, &state, Timestamp::now());
    print!("{}", render::inspection(&inspection));
    if inspection.status != Status::Ready {
        return Err(Error::Transaction(
            "not sent: the signatures are not enough yet (see Status above)".to_string(),
        ));
    }
    let hash = transaction.hash();
    let hash_hex = multisig::hash_hex(&hash);
    match (client.put_transaction(&transaction), &source) {
        (Ok(_), _) => log::info(format!("Sent {hash_hex}, waiting for its execution...")),
        // CSPR.cloud may have sent it already.
        (Err(error), Source::Cloud(_)) => log::warn(format!(
            "{error}; CSPR.cloud may have sent it already, waiting for its execution..."
        )),
        (Err(error), Source::File(_)) => return Err(error),
    }
    let result = wait_for(&client, hash, timeout, matches!(source, Source::Cloud(_)))?;
    let consumed = result
        .consumed
        .map(|gas| format!(" (gas consumed: {gas})"))
        .unwrap_or_default();
    if let Some(message) = result.error_message {
        return Err(Error::AccountTransactionFailed(format!(
            "{hash_hex}{consumed}: {}",
            render::execution_error(&message)
        )));
    }
    log::info(format!("Transaction {hash_hex} executed{consumed}."));
    if decode_account_change(&transaction).is_some() {
        print!(
            "{}",
            render::state(
                &account_state(&client.account(account)?),
                &BTreeSet::new(),
                None
            )
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use casper_types::{InitiatorAddr, SecretKey, TimeDiff};
    use odra_casper_signing::build::{unsigned_transfer_v1, Header};

    use super::*;

    fn key(n: u8) -> SecretKey {
        SecretKey::ed25519_from_bytes([n; 32]).unwrap()
    }

    fn transfer(motes: u64) -> Transaction {
        unsigned_transfer_v1(
            Header {
                chain_name: "casper-test".to_string(),
                timestamp: Timestamp::from(1_800_000_000_000),
                ttl: TimeDiff::from_seconds(1800),
                payment: 100_000_000,
            },
            InitiatorAddr::AccountHash(PublicKey::from(&key(1)).to_account_hash()),
            PublicKey::from(&key(9)).to_account_hash(),
            motes.into(),
            None,
        )
        .unwrap()
    }

    fn dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cargo-odra-tx-merge-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn merges_odra_sig_lines_and_signed_files() {
        let dir = dir();
        let unsigned = transfer(1);
        let file = dir.join("tx.json");
        write_transaction(
            &file,
            &merge_approvals(unsigned.clone(), [sign_transaction(&unsigned, &key(1))]).unwrap(),
        )
        .unwrap();
        // Machine 2 sends an odra-sig line, machine 3 a signed copy of the file.
        let line = SignatureString::new(unsigned.hash(), sign_transaction(&unsigned, &key(2)))
            .unwrap()
            .to_string();
        let copy = dir.join("tx-3.json");
        write_transaction(
            &copy,
            &merge_approvals(unsigned.clone(), [sign_transaction(&unsigned, &key(3))]).unwrap(),
        )
        .unwrap();
        let output = dir.join("merged.json");
        merge(&file, &[line, copy.display().to_string()], &output).unwrap();
        let merged = read_transaction(&output).unwrap();
        assert_eq!(merged.hash(), unsigned.hash());
        assert_eq!(merged.approvals().len(), 3);
        merged.verify().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_signatures_of_another_transaction() {
        let dir = dir().join("other");
        std::fs::create_dir_all(&dir).unwrap();
        let ours = transfer(1);
        let theirs = transfer(2);
        let file = dir.join("tx.json");
        write_transaction(&file, &ours).unwrap();
        let other_file = dir.join("other.json");
        write_transaction(&other_file, &theirs).unwrap();
        let output = dir.join("merged.json");
        assert!(merge(&file, &[other_file.display().to_string()], &output).is_err());
        let foreign = SignatureString::new(theirs.hash(), sign_transaction(&theirs, &key(2)))
            .unwrap()
            .to_string();
        assert!(merge(&file, &[foreign], &output).is_err());
        assert!(merge(&file, &["odra-sig:nonsense".to_string()], &output).is_err());
        assert!(!output.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
