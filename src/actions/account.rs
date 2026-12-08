//! `cargo odra account`: reads an account's associated keys and thresholds, and changes them.

use std::{
    collections::BTreeSet,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use casper_types::{
    account::AccountHash,
    PublicKey,
    SecretKey,
    TimeDiff,
    Timestamp,
    TransactionHash,
};
use odra_casper_account_manager::{plan, AccountChange, Warning, ACCOUNT_MANAGER_WASM};
use odra_casper_signing::{FileTransport, SignatureString, SigningTransport};

use crate::{
    account::{
        account_state,
        config::{Env, Overrides},
        key::KeyArg,
        multisig::{self, Signing},
        render,
        rpc::{Execution, RpcClient},
        transaction::{cspr_to_motes, session_transaction, SessionParams},
    },
    errors::Error,
    log,
};

/// How often to ask the node whether the transaction was executed.
const POLL_INTERVAL: Duration = Duration::from_secs(3);

pub fn load_secret_key(path: &Path) -> Result<SecretKey, Error> {
    SecretKey::from_file(path)
        .map_err(|error| Error::AccountSecretKey(format!("{}: {error}", path.display())))
}

/// The full hash, as explorers show it (the `Display` of a hash abbreviates it; the `Debug` of
/// a `Digest` is its hex).
fn transaction_hash_hex(hash: &TransactionHash) -> String {
    multisig::hash_hex(hash)
}

/// `cargo odra account info`: prints the keys, weights, thresholds and balance of `key`'s
/// account, or of the configured secret key's account.
pub fn info(overrides: &Overrides, key: Option<KeyArg>) -> Result<(), Error> {
    let env = Env::load();
    let client = RpcClient::new(env.network(overrides)?);
    let own_key = match env.secret_key(overrides) {
        Some(path) => Some(PublicKey::from(&load_secret_key(&path)?).to_account_hash()),
        None => None,
    };
    let account_hash = match (&key, own_key) {
        (Some(key), _) => key.account_hash(),
        (None, Some(own)) => own,
        (None, None) => {
            return Err(Error::MissingAccountConfig(
                "an account to show, or --secret-key or ODRA_CASPER_LIVENET_SECRET_KEY_PATH"
                    .to_string(),
            ))
        }
    };
    let account = client.account(account_hash)?;
    let balance = client.balance(account_hash)?;
    let own_keys: BTreeSet<_> = own_key.into_iter().collect();
    println!("Account {}", account_hash.to_formatted_string());
    print!(
        "{}",
        render::state(&account_state(&account), &own_keys, Some(balance))
    );
    Ok(())
}

/// What a command that changes an account needs besides the change itself.
pub struct ChangeOptions {
    pub overrides: Overrides,
    /// The account to change; the secret key's own account when not given.
    pub account: Option<KeyArg>,
    /// The payment limit, in CSPR.
    pub gas: String,
    /// Answer yes to the warnings.
    pub yes: bool,
    /// Wait at most this long for the execution result.
    pub timeout: Duration,
    /// When the key cannot sign alone: write the transaction file here instead of creating an
    /// awaiting transaction on CSPR.cloud.
    pub offline: Option<PathBuf>,
}

/// Checks the change against the account, shows it, asks about the warnings, sends the
/// account manager wasm and waits for the result.
pub fn change(change: AccountChange, options: ChangeOptions) -> Result<(), Error> {
    let env = Env::load();
    let client = RpcClient::new(env.network(&options.overrides)?);
    let signing_config = env.signing(&options.overrides)?;
    let payment_amount = cspr_to_motes(&options.gas)?;
    let secret_key = load_secret_key(&signing_config.secret_key)?;
    let signer: AccountHash = PublicKey::from(&secret_key).to_account_hash();
    let account_hash = options
        .account
        .as_ref()
        .map(KeyArg::account_hash)
        .unwrap_or(signer);

    let state = account_state(&client.account(account_hash)?);
    let own_keys: BTreeSet<_> = [signer].into_iter().collect();
    let plan = plan(&state, &change, &own_keys)
        .map_err(|error| Error::InvalidAccountChange(render::validation_error(&error)))?;
    // A change needs the current key_management weight, which is at least deployment.
    let signing = match multisig::signing(&state, &signer, state.key_management) {
        Signing::NotAssociated => {
            return Err(Error::NotAssociatedKey(format!(
                "The change cannot be applied: {} is not an associated key of the account, so \
                 its signature would make the node reject the transaction.",
                signer.to_formatted_string()
            )))
        }
        signing => signing,
    };

    println!("Account {}", account_hash.to_formatted_string());
    print!("{}", render::diff(&plan.before, &plan.after, &own_keys));
    let with_others = matches!(signing, Signing::WithOthers { .. });
    if with_others && options.offline.is_none() {
        if let Some(reason) = multisig::cspr_cloud_sends_early(&state, state.key_management) {
            return Err(Error::CsprCloudSendsEarly(format!(
                "{reason}. Nothing was sent: run the command again with --offline <dir> and pass \
                 the transaction file to the other signers"
            )));
        }
    }
    // Below key_management the other keys sign it through the transport: no need to warn.
    let warnings: Vec<Warning> = plan
        .warnings
        .iter()
        .filter(|warning| !(with_others && matches!(warning, Warning::NeedsMoreSignatures { .. })))
        .cloned()
        .collect();
    for warning in &warnings {
        log::warn(render::warning(warning));
    }
    let action = match (with_others, &options.offline) {
        (true, Some(_)) => "write the transaction file",
        (true, None) => "create the awaiting transaction on CSPR.cloud",
        (false, _) => "send the transaction",
    };
    render::confirm(
        &warnings,
        action,
        options.yes,
        io::stdin().is_terminal(),
        &mut io::stdin().lock(),
        &mut io::stdout(),
    )?;

    let ttl = match signing {
        Signing::WithOthers { .. } => client.max_ttl().unwrap_or_else(|error| {
            log::warn(format!(
                "{error}; the transaction lives {}",
                multisig::DEFAULT_MAX_TTL
            ));
            multisig::DEFAULT_MAX_TTL
        }),
        _ => TimeDiff::from_seconds(signing_config.ttl_seconds),
    };
    let chain_name = signing_config.chain_name.clone();
    let transaction = session_transaction(
        ACCOUNT_MANAGER_WASM,
        change.to_runtime_args(),
        SessionParams {
            chain_name: signing_config.chain_name,
            timestamp: Timestamp::now(),
            ttl,
            payment_amount,
            gas_price_tolerance: signing_config.gas_price_tolerance,
            initiator: SessionParams::initiator(account_hash, &secret_key),
        },
        &secret_key,
    )?;

    let (hash, result) = match signing {
        Signing::WithOthers { weight, missing } => {
            let hash = transaction.hash();
            let hash_hex = multisig::hash_hex(&hash);
            let expires = transaction.timestamp().saturating_add(ttl);
            log::info(format!(
                "Your key weighs {weight}, below the account's key_management threshold ({}): \
                 the other associated keys must add {missing} more. The transaction expires at \
                 {expires}.",
                state.key_management
            ));
            if let Some(dir) = &options.offline {
                std::fs::create_dir_all(dir).map_err(Error::IO)?;
                let transport = FileTransport::new(dir.clone());
                transport
                    .publish(&transaction)
                    .map_err(|error| Error::Transaction(error.to_string()))?;
                let path = transport.path(&hash);
                let approval = transaction
                    .approvals()
                    .into_iter()
                    .next()
                    .expect("signed above");
                let line = SignatureString::new(hash, approval)
                    .map_err(|error| Error::Transaction(error.to_string()))?;
                log::info(format!("Wrote {}", path.display()));
                println!("Your signature: {line}");
                println!(
                    "Pass the file to the other signers: each runs `cargo odra tx sign {}` and \
                     sends back the odra-sig line it prints (or the signed file). Add them with \
                     `cargo odra tx merge {} <odra-sig...> --output {}`, then send it with \
                     `cargo odra tx send {}`.",
                    path.display(),
                    path.display(),
                    path.display(),
                    path.display()
                );
                return Ok(());
            }
            let transport = multisig::cspr_cloud(&env.network(&options.overrides)?, &chain_name)?;
            transport
                .publish(&transaction)
                .map_err(|error| Error::Transaction(error.to_string()))?;
            log::info(format!(
                "Created awaiting transaction {hash_hex} on CSPR.cloud. The other signers run \
                 `cargo odra tx sign {hash_hex}`; CSPR.cloud sends it once their weight \
                 reaches the deployment threshold ({}, equal to key_management here). Waiting \
                 for its execution (Ctrl+C leaves it pending; `cargo odra tx status {hash_hex}` \
                 checks it later)...",
                state.deployment
            ));
            let wait = Duration::from_millis(ttl.millis()).max(options.timeout);
            (hash, wait_for(&client, hash, wait, true)?)
        }
        _ => {
            let hash = client.put_transaction(&transaction)?;
            log::info(format!(
                "Sent transaction {}, waiting for its execution...",
                transaction_hash_hex(&hash)
            ));
            (hash, wait_for(&client, hash, options.timeout, false)?)
        }
    };
    let hash_hex = transaction_hash_hex(&hash);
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

    let after = account_state(&client.account(account_hash)?);
    print!("{}", render::state(&after, &own_keys, None));
    if after != plan.after {
        log::warn("the account differs from the planned configuration; someone else may have changed it meanwhile");
    }
    Ok(())
}

/// Polls the node until the transaction is executed, at most `timeout`. While the other
/// signatures are being collected (`pending_unknown`) the node does not know the transaction
/// yet, and that is not an error.
pub fn wait_for(
    client: &RpcClient,
    hash: TransactionHash,
    timeout: Duration,
    pending_unknown: bool,
) -> Result<Execution, Error> {
    let hash_hex = transaction_hash_hex(&hash);
    let started = Instant::now();
    loop {
        match client.execution_result(hash) {
            Ok(Some(result)) => return Ok(result),
            Ok(None) => {}
            Err(Error::Rpc(_)) if pending_unknown => {}
            Err(error) => return Err(error),
        }
        if started.elapsed() > timeout {
            return Err(Error::AccountTransactionTimeout(format!(
                "{hash_hex} was not executed within {} s; check it later with `cargo odra tx \
                 status {hash_hex}`",
                timeout.as_secs()
            )));
        }
        thread::sleep(POLL_INTERVAL);
    }
}
