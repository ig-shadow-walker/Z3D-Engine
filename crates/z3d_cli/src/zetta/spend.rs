//! Nothing costs credits by accident: every paid command prices itself first and then spends only
//! with `--yes`, with `--max-credits N` at or above the price, or after a person says yes in a
//! terminal. Without a terminal and without either flag it stops with SPEND_NOT_CONFIRMED and
//! spends nothing. `--dry-run` shows the price and stops.

use std::io::{self, BufRead, IsTerminal, Write};

use serde_json::{Value, json};

use super::{ZResult, ZettaError};

/// The spend flags every paid command takes.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct SpendArgs {
    /// Show the price and stop: nothing is uploaded or spent.
    #[arg(long)]
    pub dry_run: bool,
    /// Spend only if the price is at most this many credits (1 credit = €0.01).
    #[arg(long, value_name = "N")]
    pub max_credits: Option<u64>,
    /// Spend without asking.
    #[arg(long)]
    pub yes: bool,
    /// Reusing a key never charges twice: pass the same one to retry safely.
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: Option<String>,
}

/// What to do after pricing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Go,
    DryRun,
}

/// Decides whether to spend `credits` on `what`.
pub fn authorize(credits: u64, quote: &Value, flags: &SpendArgs, what: &str) -> ZResult<Decision> {
    if flags.dry_run {
        return Ok(Decision::DryRun);
    }
    let details = json!({ "credits": credits, "lines": quote.get("lines").cloned().unwrap_or(Value::Null), "limit": flags.max_credits });
    if let Some(limit) = flags.max_credits
        && credits > limit
    {
        return Err(ZettaError::new("SPEND_LIMIT", format!("{what} costs {credits} credits, more than the limit of {limit}.")).details(details).hint(format!("Raise it with --max-credits {credits} (after the person agrees to the price).")));
    }
    if credits == 0 || flags.yes || flags.max_credits.is_some() {
        return Ok(Decision::Go);
    }
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        eprint!("{what} will spend {credits} credit{}. Continue? [y/N] ", if credits == 1 { "" } else { "s" });
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line)?;
        if matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Ok(Decision::Go);
        }
        return Err(ZettaError::new("SPEND_NOT_CONFIRMED", "Cancelled; nothing was spent.").details(details));
    }
    Err(ZettaError::new("SPEND_NOT_CONFIRMED", format!("{what} costs {credits} credits. Confirm with --yes or --max-credits {credits}.")).details(details).hint("Show the person the price and ask before spending; then repeat with --max-credits."))
}

/// The JSON a dry run prints.
pub fn dry_run_value(credits: u64, quote: &Value, extra: Value) -> Value {
    let mut value = json!({ "dryRun": true, "credits": credits, "lines": quote.get("lines").cloned().unwrap_or(json!([])) });
    if let (Some(obj), Value::Object(more)) = (value.as_object_mut(), extra) {
        obj.extend(more);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spending_needs_a_yes_or_a_limit() {
        let q = json!({ "credits": 42, "lines": [] });
        let none = SpendArgs::default();
        assert_eq!(authorize(42, &q, &SpendArgs { dry_run: true, ..none.clone() }, "It").unwrap(), Decision::DryRun);
        assert_eq!(authorize(42, &q, &SpendArgs { yes: true, ..none.clone() }, "It").unwrap(), Decision::Go);
        assert_eq!(authorize(42, &q, &SpendArgs { max_credits: Some(50), ..none.clone() }, "It").unwrap(), Decision::Go);
        assert_eq!(authorize(42, &q, &SpendArgs { max_credits: Some(10), ..none.clone() }, "It").unwrap_err().code, "SPEND_LIMIT");
        assert_eq!(authorize(0, &q, &none, "It").unwrap(), Decision::Go);
        // Tests run without a terminal: no flag means no spending.
        assert_eq!(authorize(42, &q, &none, "It").unwrap_err().code, "SPEND_NOT_CONFIRMED");
    }
}
