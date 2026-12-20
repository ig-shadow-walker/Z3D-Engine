//! The account side of Zetta 3D: who is signed in, the plan and credits, usage, connections and
//! trial codes (`account`); engines, plan rights and prices (`catalog`); plans and the links to buy
//! or manage them (`billing`, which never sees a card); and API keys for machines without a
//! browser (`apikey`). The same commands and flags as the zetta CLI.
//!
//! Left out on purpose: `billing agent-plan` (it charges the card on file), `account onboarding`,
//! `account early-access` and `account delete` (account housekeeping for the website).

use clap::Subcommand;
use serde_json::{Value, json};

use super::client::{Client, Req};
use super::credentials::{self, Credential, Kind, Profile};
use super::{Out, ZResult, ZettaError, exit, pretty};

/// The engine and finishing-tool tables, generated from the Zetta SDK's own (`ENGINES`,
/// `REFINE_TOOLS` in @zetta3d/sdk 0.1.1): what `catalog engines` prints without --images.
const CATALOG: &str = include_str!("catalog.json");

#[derive(Subcommand, Clone, Debug)]
pub enum AccountCommand {
    /// The account: email, plan, trial, Agent plan, credits and access.
    Show,
    /// Credit balances per pool (3D credits pay for models and finishing tools, 1 credit = €0.01;
    /// AI tokens pay for AI helpers), and whether the plan can spend them.
    Credits,
    /// Usage history, newest first (what was charged and refunded, and where), or this period's
    /// totals with --breakdown.
    Usage {
        /// One balance only: `credits` (3D credits) or `ai-tokens`.
        #[arg(long, value_parser = ["credits", "ai-tokens"])]
        meter: Option<String>,
        /// Totals for this billing period by feature (and AI tier) instead of the entries.
        #[arg(long)]
        breakdown: bool,
        /// Entries per page (1–100, default 25).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: Option<u32>,
        /// Entries older than this cursor (the `nextCursor` of the previous page).
        #[arg(long)]
        before: Option<String>,
        /// Every page.
        #[arg(long)]
        all: bool,
    },
    /// Plugins, CLIs and engines connected to the account (Z3D among them), with versions and
    /// when each was last seen. Needs the browser sign-in.
    Connections,
    /// Redeem a trial code: 10 days of the Basic plan, free (accounts without a plan). Needs the
    /// browser sign-in.
    Redeem {
        /// The code (ZETTA-7KQ2-M9XD, any case, with or without dashes) or the link carrying it.
        code: String,
    },
}

#[derive(Subcommand, Clone, Debug)]
pub enum CatalogCommand {
    /// The 3D engines and finishing tools and what each supports (inputs, qualities, polygon
    /// ranges, defaults); with --images, the image engines this account can use.
    Engines {
        /// The image engines available to the account instead (needs the sign-in).
        #[arg(long)]
        images: bool,
    },
    /// What the plan allows: whether it's paid (threeD.paidPlan), engines, finishing tools, private
    /// models, multi-view, low-poly, quads, polygon budgets, jobs at once, image editing, 4K, pro
    /// engine, and a free account's free pictures left (images.freeImagesLeft).
    Entitlements,
    /// The credit price of every 3D option (1 credit = €0.01).
    Pricing,
}

#[derive(Subcommand, Clone, Debug)]
pub enum BillingCommand {
    /// 3D plans, credit packs and Agent plans, with what each includes and costs. Free accounts get
    /// free credits for Zetta N2 models and 10 free pictures; every other engine, the finishing
    /// tools, pipelines and more pictures need a 3D plan (or a trial code).
    Plans,
    /// The subscription and Agent plan: status and renewal dates.
    Subscription,
    /// A secure checkout link to buy a 3D plan, a credit pack or an Agent plan, for the person to
    /// open (payment happens on the hosted page; z3d never sees a card). Needs the browser sign-in.
    Checkout {
        /// The 3D plan (basic, creator, ... or a raw price id).
        plan: Option<String>,
        /// Pay the 3D plan yearly.
        #[arg(long)]
        yearly: bool,
        /// The credit pack with this many credits instead of a plan.
        #[arg(long)]
        pack: Option<u64>,
        /// This Agent plan instead (plus, or "Agent Plus").
        #[arg(long)]
        agent: Option<String>,
    },
    /// A link to manage the subscription, Agent plan, card and invoices. Needs the browser sign-in.
    Portal,
}

#[derive(Subcommand, Clone, Debug)]
pub enum ApiKeyCommand {
    /// Make an API key for scripts, CI or a server (a paid plan; 10 keys at most). The whole key is
    /// printed once and never again, unless --save keeps it as this computer's sign-in instead.
    Create {
        /// What the key is for (at most 60 characters), e.g. "ci".
        name: String,
        /// Save the key as z3d's Zetta sign-in on this computer instead of printing it (replaces
        /// the browser sign-in, so key management and billing need `z3d connect zetta` again).
        #[arg(long)]
        save: bool,
    },
    /// The API keys: name, hint and when each was last used (never the keys themselves).
    List,
    /// Revoke an API key: anything using it stops working at once.
    Revoke {
        /// The key's id (`z3d zetta apikey list`).
        id: u64,
        /// Revoke without asking.
        #[arg(long)]
        yes: bool,
    },
    /// What the API keys did over recent days: requests, errors, jobs, credits and AI tokens.
    Usage {
        /// One key only: its id or its name (default: every key).
        #[arg(long)]
        key: Option<String>,
        /// How many days back (1–90, default 30).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=90))]
        days: Option<u32>,
    },
    /// Requests made with the API keys, newest first (kept 90 days).
    Logs {
        /// One key only: its id or its name.
        #[arg(long)]
        key: Option<String>,
        /// Only failed requests (status 400 and up).
        #[arg(long)]
        errors: bool,
        /// Older than this request id (the `nextCursor` of the previous page).
        #[arg(long)]
        before: Option<u64>,
        /// Requests per page (1–100, default 50).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: Option<u32>,
    },
}

/// A client for something only the browser sign-in may do (an API key is refused before any request).
fn session_client(profile: Option<&str>, what: &str) -> ZResult<Client> {
    let client = Client::connected(profile)?;
    require_session(&client, what)?;
    Ok(client)
}

fn require_session(client: &Client, what: &str) -> ZResult<()> {
    if client.is_api_key() {
        return Err(ZettaError::new("API_KEY_NOT_ALLOWED", format!("{what} needs the browser sign-in; an API key can't do it.")).hint("Run `z3d connect zetta` (and unset ZETTA_API_KEY)."));
    }
    Ok(())
}

/// `free` and `none` aren't plans any more: they can't generate, whatever credits they hold.
fn has_plan(plan: Option<&str>) -> bool {
    plan.is_some_and(|p| !p.is_empty() && p != "free" && p != "none")
}

fn pool(pool: &Value) -> Value {
    let n = |k: &str| pool[k].as_i64().unwrap_or(0);
    let mut out = pool.as_object().cloned().unwrap_or_default();
    out.insert("total".into(), json!(n("monthly") + n("purchased") + n("bonusMonthly") + n("bonus")));
    Value::Object(out)
}

fn credits_of(user: &Value) -> Value {
    json!({ "threeD": pool(&user["credits"]["threeD"]), "ai": pool(&user["credits"]["ai"]) })
}

pub fn show(client: &Client) -> ZResult<Value> {
    let me = client.get("/auth/me")?;
    let user = &me["user"];
    Ok(json!({
        "id": user["id"],
        "email": user["email"],
        "displayName": user["displayName"],
        "plan": user["paymentPlan"],
        "subscriptionStatus": user["subscriptionStatus"],
        "trial": user.get("trial").cloned().unwrap_or(Value::Null),
        "trialAvailable": user["trialAvailable"].as_bool().unwrap_or(false),
        "agentPlan": user["agentPlan"].as_bool().unwrap_or(false),
        "earlyAccess": user["earlyAccess"],
        "onboardingDone": !user["onboardingCompletedAt"].is_null(),
        "onboardingBonus": me["onboardingBonus"].as_i64().unwrap_or(0),
        "credits": credits_of(user),
        "createdAt": user["createdAt"],
    }))
}

pub fn credits(client: &Client) -> ZResult<Value> {
    let me = client.get("/auth/me")?;
    let user = &me["user"];
    let mut value = credits_of(user);
    value["plan"] = user["paymentPlan"].clone();
    value["canSpend"] = json!(has_plan(user["paymentPlan"].as_str()));
    Ok(value)
}

fn meter_code(meter: &str) -> &'static str {
    if meter == "ai-tokens" { "ai_token" } else { "three_d_credit" }
}

fn meter_label(meter: &str) -> String {
    match meter {
        "three_d_credit" => "3d_credits".into(),
        "ai_token" => "ai_tokens".into(),
        other => other.into(),
    }
}

fn usage_row(e: &Value) -> Value {
    let subject = match (e["subjectType"].as_str(), &e["subjectId"]) {
        (Some(t), id) if !id.is_null() => json!(format!("{t}:{}", id.as_i64().map(|i| i.to_string()).unwrap_or_else(|| id.to_string()))),
        _ => Value::Null,
    };
    json!({
        "id": e["id"],
        "date": e["createdAt"],
        "meter": meter_label(e["meter"].as_str().unwrap_or("")),
        "type": e["entryType"],
        "amount": e["amount"],
        "operation": e["operationType"],
        "origin": e.get("origin").cloned().unwrap_or(Value::Null),
        "tier": e["ai"]["tier"],
        "thinking": e["ai"]["thinking"],
        "subject": subject,
    })
}

pub fn usage(client: &Client, meter: Option<&str>, breakdown: bool, limit: Option<u32>, before: Option<&str>, all: bool) -> ZResult<Value> {
    let meter = meter.map(meter_code);
    if breakdown {
        if before.is_some() || all || limit.is_some() {
            return Err(ZettaError::usage("--breakdown sums the whole billing period; it takes only --meter."));
        }
        let b = client.get_with("/billing/usage/breakdown", Req::query(&[("meter", Some(meter.unwrap_or("three_d_credit").to_string()))]))?;
        let rows = |key: &str, name: &str, field: &str| -> Vec<Value> { b[key].as_array().map(|a| a.iter().map(|r| json!({ name: r[field], "amount": r["amount"], "count": r["count"] })).collect()).unwrap_or_default() };
        return Ok(json!({
            "breakdown": true,
            "meter": meter_label(b["meter"].as_str().unwrap_or("")),
            "since": b["since"],
            "total": b["total"],
            "byOperation": rows("byOperation", "operation", "operationType"),
            "byTier": rows("byTier", "tier", "tier"),
            "truncated": b["truncated"].as_bool().unwrap_or(false),
        }));
    }
    let mut entries = Vec::new();
    let mut cursor = before.map(str::to_string);
    loop {
        let page = client.get_with("/billing/usage", Req::query(&[("limit", Some(limit.unwrap_or(25).to_string())), ("before", cursor.clone()), ("meter", meter.map(str::to_string))]))?;
        entries.extend(page["entries"].as_array().into_iter().flatten().map(usage_row));
        cursor = match &page["nextCursor"] {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        };
        if !all || cursor.is_none() {
            return Ok(json!({ "entries": entries, "nextCursor": cursor }));
        }
    }
}

fn client_name(client: &str) -> &str {
    match client {
        "z3d" => "Z3D",
        "cli" => "CLI",
        "cli-mcp" => "CLI (MCP server)",
        "sdk" => "SDK",
        "unity" => "Unity",
        "blender" => "Blender",
        "unreal" => "Unreal Engine",
        other => other,
    }
}

pub fn connections(client: &Client) -> ZResult<Value> {
    require_session(client, "Listing connections")?;
    let list = client.get("/auth/connections")?;
    let rows: Vec<Value> = list["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| json!({ "client": c["client"], "name": client_name(c["client"].as_str().unwrap_or("")), "version": c["pluginVersion"], "hostVersion": c["hostVersion"], "firstSeenAt": c["firstSeenAt"], "lastSeenAt": c["lastSeenAt"] }))
        .collect();
    Ok(json!({ "connections": rows }))
}

pub fn redeem(client: &Client, code: &str) -> ZResult<Value> {
    require_session(client, "Redeeming a trial code")?;
    let code = code.trim();
    if code.len() < 4 || code.len() > 300 {
        return Err(ZettaError::usage("A trial code is 4 to 300 characters (like ZETTA-7KQ2-M9XD), or the link that carries it."));
    }
    let result = client.post("/trials/redeem", Req::body(json!({ "code": code })).once())?;
    Ok(json!({ "redeemed": true, "plan": result["plan"], "trialEndsAt": result["trialEndsAt"] }))
}

/// `z3d zetta account …`.
pub fn run_account(profile: Option<&str>, cmd: AccountCommand, out: Out) -> ZResult<u8> {
    let client = Client::connected(profile)?;
    match cmd {
        AccountCommand::Show => {
            let v = show(&client)?;
            out.result(&v, || {
                let mut lines = vec![format!(
                    "{} · {} plan{}{}",
                    v["email"].as_str().unwrap_or("?"),
                    v["plan"].as_str().unwrap_or("?"),
                    if v["trial"].is_null() { "" } else { " (trial)" },
                    if v["agentPlan"] == true { " · Agent plan" } else { "" }
                )];
                lines.push(format!("3D credits: {}   AI tokens: {}", v["credits"]["threeD"]["total"], v["credits"]["ai"]["total"]));
                if !has_plan(v["plan"].as_str()) {
                    lines.push(format!("Free account: your free credits make Zetta N2 models (`z3d zetta generate --engine n2`), and you have 10 free pictures (`z3d zetta catalog entitlements` shows how many are left). Everything else needs a plan: `z3d zetta billing plans`{}.", if v["trialAvailable"] == true { ", or redeem a trial code with `z3d zetta account redeem <code>`" } else { "" }));
                }
                lines.join("\n")
            });
        }
        AccountCommand::Credits => {
            let v = credits(&client)?;
            out.result(&v, || {
                let mut text = format!("Plan: {}\n3D credits: {} (monthly {}, bonus {}, purchased {})\nAI tokens: {}", v["plan"].as_str().unwrap_or("?"), v["threeD"]["total"], v["threeD"]["monthly"], v["threeD"]["bonus"], v["threeD"]["purchased"], v["ai"]["total"]);
                if v["canSpend"] != true {
                    text.push_str("\nFree account: these 3D credits pay for Zetta N2 models (`z3d zetta generate --engine n2`). Everything else needs a plan (`z3d zetta billing plans`) or a trial code (`z3d zetta account redeem <code>`).");
                }
                text
            });
        }
        AccountCommand::Usage { meter, breakdown, limit, before, all } => {
            let v = usage(&client, meter.as_deref(), breakdown, limit, before.as_deref(), all)?;
            out.result(&v, || pretty(&v));
        }
        AccountCommand::Connections => {
            let v = connections(&client)?;
            out.result(&v, || {
                let rows = v["connections"].as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    return "Nothing connected yet.".into();
                }
                rows.iter().map(|c| format!("{}  {}  last seen {}", c["name"].as_str().unwrap_or("?"), c["version"].as_str().unwrap_or("-"), c["lastSeenAt"].as_str().unwrap_or("-").chars().take(10).collect::<String>())).collect::<Vec<_>>().join("\n")
            });
        }
        AccountCommand::Redeem { code } => {
            let v = redeem(&client, &code)?;
            out.result(&v, || format!("Trial started: the {} plan, free until {}. Subscribe before then to keep it: `z3d zetta billing plans`.", v["plan"].as_str().unwrap_or("?"), v["trialEndsAt"].as_str().unwrap_or("?").chars().take(10).collect::<String>()));
        }
    }
    Ok(exit::OK)
}

/// The engine and finishing-tool tables (no request).
pub fn engines_table() -> Value {
    serde_json::from_str(CATALOG).unwrap_or(Value::Null)
}

/// Image engines by their public names (flash, pro, image-N), as `--engine` takes them.
pub fn image_engines(client: &Client) -> ZResult<Value> {
    let response = client.get("/2d/models")?;
    let default = response["default"].clone();
    let mut extra = 0;
    let engines: Vec<Value> = response["models"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let label = m["label"].as_str().unwrap_or("").trim().to_ascii_lowercase();
            let name = if label == "flash" || label == "pro" {
                label
            } else {
                extra += 1;
                format!("image-{extra}")
            };
            json!({ "name": name, "resolutions": m.get("resolutions").cloned().unwrap_or(json!([])), "locked": m["locked"].as_bool().unwrap_or(false), "lockedReason": m.get("lockedReason").cloned().unwrap_or(Value::Null), "default": m["id"] == default })
        })
        .collect();
    Ok(json!({ "imageEngines": engines }))
}

pub fn entitlements(client: &Client) -> ZResult<Value> {
    let three = client.get("/3d/entitlements")?;
    let images = client.get("/2d/entitlements")?;
    let e = &three["entitlements"];
    let b = |k: &str| e[k].as_bool().unwrap_or(false);
    let i = &images["entitlements"];
    Ok(json!({
        "plan": three["plan"],
        "threeD": {
            // Every account generates: a free one plain Zetta N2 models from its free credits.
            "generate": true,
            "paidPlan": b("allowsPrivateGenerations"),
            // Zetta N3 is unlocked by the same plan flag as N2.5; N2 is open to every account.
            "engines": { "n3": b("allowsZettaN25"), "n25": b("allowsZettaN25"), "n2": true, "np1": b("allowsZettaNp1"), "np15": b("allowsZettaNp1") },
            "finishingTools": b("allowsPostProcess"),
            "privateModels": b("allowsPrivateGenerations"),
            "maxMultiViewImages": e["maxMultiViewImages"],
            "lowPoly": b("allowsLowPoly"),
            "quads": b("allowsQuadMesh"),
            "customFaceCount": b("allowsCustomFaceCount"),
            "maxFaceCount": e["maxFaceCount"],
            "maxConcurrentJobs": if e["maxConcurrentJobs"].is_null() { e["concurrency"]["total"].clone() } else { e["maxConcurrentJobs"].clone() },
        },
        "images": images_entitlements(i),
    }))
}

/// The picture side of the entitlements: a free account's 10 pictures at 1K (null on a paid plan,
/// which is unlimited), and a paid plan's Pro pictures when it has a monthly number.
fn images_entitlements(i: &Value) -> Value {
    let mut images = json!({
        "editing": i["allowsImageEditing"],
        "fourK": i["allows4kImages"],
        "proEngine": i["allowsProImageModel"],
        "maxResolution": i.get("maxImageResolution").cloned().unwrap_or(Value::Null),
        "freeImageLimit": i.get("freeImageLimit").cloned().unwrap_or(Value::Null),
        "freeImagesLeft": i.get("freeImagesLeft").cloned().unwrap_or(Value::Null),
    });
    if let Some(left) = i.get("proPicturesLeft") {
        images["proPicturesPerMonth"] = i.get("proPicturesPerMonth").cloned().unwrap_or(Value::Null);
        images["proPicturesLeft"] = left.clone();
        images["proPicturesResetAt"] = i.get("proPicturesResetAt").cloned().unwrap_or(Value::Null);
    }
    images
}

pub fn pricing(client: &Client) -> ZResult<Value> {
    let result = client.get("/3d/pricing")?;
    let label_of = |model: &Value| match model.as_str() {
        Some("n3") => json!("Zetta N3"),
        Some("n25") => json!("Zetta N2.5"),
        Some("n2") => json!("Zetta N2"),
        Some("np1") => json!("Zetta NP1"),
        Some("np15") => json!("Zetta NP1.5"),
        Some(other) => json!(other),
        None => Value::Null,
    };
    let items: Vec<Value> = result["items"].as_array().into_iter().flatten().map(|i| json!({ "code": i["code"], "kind": i["kind"], "label": i["label"], "credits": i["credits"], "engine": i["model"], "engineLabel": label_of(&i["model"]) })).collect();
    Ok(json!({ "items": items }))
}

/// `z3d zetta catalog …`.
pub fn run_catalog(profile: Option<&str>, cmd: CatalogCommand, out: Out) -> ZResult<u8> {
    match cmd {
        CatalogCommand::Engines { images: false } => {
            let v = engines_table();
            out.result(&v, || {
                let mut lines = vec!["3D engines (z3d zetta generate --engine <flag>; free accounts generate with n2 from their free credits, every other engine needs a paid plan):".to_string()];
                for e in v["generate"].as_array().into_iter().flatten() {
                    let flag = e["flag"].as_str().unwrap_or("");
                    let flag = if e["default"] == true { format!("{flag} (default)") } else if e["freeDefault"] == true { format!("{flag} (free accounts' default)") } else { flag.to_string() };
                    lines.push(format!("  {:<28} {:<12} {}", flag, e["label"].as_str().unwrap_or(""), e["description"].as_str().unwrap_or("")));
                }
                lines.push("Finishing tools (z3d zetta refine <tool>):".into());
                for t in v["refine"].as_array().into_iter().flatten() {
                    lines.push(format!("  {:<10} {}", t["tool"].as_str().unwrap_or(""), t["description"].as_str().unwrap_or("")));
                }
                lines.push("Full detail (limits, defaults, options): z3d zetta catalog engines --json".into());
                lines.join("\n")
            });
        }
        CatalogCommand::Engines { images: true } => {
            let v = image_engines(&Client::connected(profile)?)?;
            out.result(&v, || pretty(&v));
        }
        CatalogCommand::Entitlements => {
            let v = entitlements(&Client::connected(profile)?)?;
            out.result(&v, || pretty(&v));
        }
        CatalogCommand::Pricing => {
            let v = pricing(&Client::connected(profile)?)?;
            out.result(&v, || v["items"].as_array().into_iter().flatten().map(|i| format!("{:<12} {:<28} {:<12} {}", i["kind"].as_str().unwrap_or(""), i["code"].as_str().unwrap_or(""), i["engineLabel"].as_str().unwrap_or("any"), i["credits"])).collect::<Vec<_>>().join("\n"));
        }
    }
    Ok(exit::OK)
}

fn squash(text: &str) -> String {
    text.to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).collect()
}

/// "Agent - Plus" → "Agent Plus", as the website titles it.
fn agent_title(name: &str) -> String {
    name.split(" - ").map(str::trim).collect::<Vec<_>>().join(" ")
}

fn money(amount: i64, currency: &str) -> String {
    let symbol = match currency.to_ascii_lowercase().as_str() {
        "eur" => "€",
        "usd" => "$",
        "gbp" => "£",
        _ => "",
    };
    if symbol.is_empty() { format!("{:.2} {}", amount as f64 / 100.0, currency.to_ascii_uppercase()) } else { format!("{symbol}{:.2}", amount as f64 / 100.0) }
}

/// Agent plans on sale (monthly), smallest first.
fn agent_plans(pricing: &Value) -> Vec<Value> {
    let mut plans: Vec<Value> = pricing["aiAddOns"].as_array().into_iter().flatten().filter(|a| a["interval"].as_str().unwrap_or("month") != "year").cloned().collect();
    plans.sort_by_key(|a| a["aiTokens"].as_i64().unwrap_or(0));
    plans
}

fn find_agent_plan<'a>(plans: &'a [Value], query: &str) -> Option<&'a Value> {
    let q = squash(query);
    let strip = |s: &str| s.strip_prefix("agent").or_else(|| s.strip_prefix("ai")).unwrap_or(s).to_string();
    let short = strip(&q);
    plans.iter().find(|p| {
        let full = squash(p["name"].as_str().unwrap_or(""));
        p["priceId"].as_str() == Some(query.trim()) || full == q || strip(&full) == short
    })
}

fn find_plan<'a>(pricing: &'a Value, query: &str) -> Option<&'a Value> {
    let q = squash(query);
    pricing["plans"].as_array()?.iter().find(|p| p["plan"].as_str() == Some(query) || squash(p["name"].as_str().unwrap_or("")) == q || squash(p["plan"].as_str().unwrap_or("")) == q)
}

fn price_of(price: &Value) -> Value {
    if price.is_null() {
        return Value::Null;
    }
    json!({ "price": money(price["amount"].as_i64().unwrap_or(0), price["currency"].as_str().unwrap_or("eur")), "priceId": price["id"] })
}

pub fn plans(client: &Client) -> ZResult<Value> {
    let pricing = client.get_with("/pricing", Req { auth: false, ..Req::default() })?;
    let plans: Vec<Value> = pricing["plans"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let mut threed = p["threeD"].clone();
            if let Some(obj) = threed.as_object_mut() {
                let total = obj.get("concurrency").and_then(|c| c.get("total")).cloned();
                obj.remove("concurrency");
                if obj.get("maxConcurrentJobs").is_none_or(Value::is_null) {
                    obj.insert("maxConcurrentJobs".into(), total.unwrap_or(Value::Null));
                }
            }
            json!({ "plan": p["plan"], "name": p["name"], "monthly": price_of(&p["monthly"]), "yearly": price_of(&p["yearly"]), "threeDCredits": p["threeDCredits"], "aiTokens": p["aiTokens"], "threeD": threed, "image": p["image"] })
        })
        .collect();
    let packs: Vec<Value> = pricing["creditPacks"].as_array().into_iter().flatten().map(|k| json!({ "name": k["name"], "credits": k["credits"], "price": money(k["amount"].as_i64().unwrap_or(0), k["currency"].as_str().unwrap_or("eur")), "priceId": k["priceId"] })).collect();
    let agents: Vec<Value> = agent_plans(&pricing).iter().map(|a| json!({ "name": agent_title(a["name"].as_str().unwrap_or("")), "aiTokens": a["aiTokens"], "price": money(a["amount"].as_i64().unwrap_or(0), a["currency"].as_str().unwrap_or("eur")), "priceId": a["priceId"] })).collect();
    Ok(json!({ "plans": plans, "creditPacks": packs, "agentPlans": agents }))
}

pub fn subscription(client: &Client) -> ZResult<Value> {
    let sub = client.get("/billing/subscription")?;
    let add_on = &sub["aiAddOn"];
    let ai = if add_on.is_null() {
        Value::Null
    } else {
        let name = if add_on["priceId"].is_string() {
            client.get_with("/pricing", Req { auth: false, ..Req::default() }).ok().and_then(|p| p["aiAddOns"].as_array().and_then(|a| a.iter().find(|x| x["priceId"] == add_on["priceId"]).map(|x| json!(agent_title(x["name"].as_str().unwrap_or("")))))).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        json!({ "name": name, "priceId": add_on["priceId"], "tokens": add_on["tokens"], "status": add_on["status"], "cancelAtPeriodEnd": add_on["cancelAtPeriodEnd"], "currentPeriodEnd": add_on["currentPeriodEnd"] })
    };
    Ok(json!({ "plan": sub["plan"], "status": sub["status"], "priceId": sub["priceId"], "cancelAtPeriodEnd": sub["cancelAtPeriodEnd"], "currentPeriodEnd": sub["currentPeriodEnd"], "manageable": sub["manageable"], "aiAddOn": ai }))
}

pub fn checkout(client: &Client, plan: Option<&str>, yearly: bool, pack: Option<u64>, agent: Option<&str>) -> ZResult<Value> {
    let chosen = [plan.is_some(), pack.is_some(), agent.is_some()].iter().filter(|b| **b).count();
    if chosen > 1 {
        return Err(ZettaError::usage("Buy one thing per checkout: a plan, --pack or --agent."));
    }
    if chosen == 0 {
        return Err(ZettaError::usage("Name a plan (`z3d zetta billing checkout creator`), a pack (--pack 1000) or an Agent plan (--agent plus)."));
    }
    require_session(client, "Buying")?;
    let item = if let Some(p) = plan.filter(|p| p.starts_with("price_")) {
        json!({ "kind": "price", "name": p, "priceId": p })
    } else {
        let pricing = client.get_with("/pricing", Req { auth: false, ..Req::default() })?;
        let agents = agent_plans(&pricing);
        let agent_names = if agents.is_empty() { "none".to_string() } else { agents.iter().map(|a| agent_title(a["name"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(", ") };
        if let Some(credits) = pack {
            let found = pricing["creditPacks"].as_array().into_iter().flatten().find(|k| k["credits"].as_u64() == Some(credits)).cloned();
            let Some(k) = found.filter(|k| k["priceId"].is_string()) else {
                let packs: Vec<String> = pricing["creditPacks"].as_array().into_iter().flatten().map(|k| k["credits"].to_string()).collect();
                return Err(ZettaError::usage(format!("There's no {credits}-credit pack. Packs: {}.", packs.join(", "))));
            };
            json!({ "kind": "pack", "name": k["name"].as_str().map(str::to_string).unwrap_or_else(|| format!("{credits} credits")), "priceId": k["priceId"] })
        } else if let Some(a) = agent {
            if yearly {
                return Err(ZettaError::usage("Agent plans are billed monthly; leave out --yearly."));
            }
            let Some(found) = find_agent_plan(&agents, a) else {
                return Err(ZettaError::usage(format!("Unknown Agent plan \"{a}\". Agent plans: {agent_names}.")));
            };
            json!({ "kind": "agent_plan", "name": agent_title(found["name"].as_str().unwrap_or("")), "priceId": found["priceId"] })
        } else {
            let query = plan.unwrap_or_default();
            if let Some(p) = find_plan(&pricing, query) {
                let price = if yearly { &p["yearly"] } else { &p["monthly"] };
                let Some(id) = price["id"].as_str() else {
                    return Err(ZettaError::usage(format!("{} has no {} price.", p["name"].as_str().unwrap_or(query), if yearly { "yearly" } else { "monthly" })));
                };
                json!({ "kind": "plan", "name": p["name"], "priceId": id })
            } else if let Some(a) = find_agent_plan(&agents, query).filter(|_| !yearly) {
                json!({ "kind": "agent_plan", "name": agent_title(a["name"].as_str().unwrap_or("")), "priceId": a["priceId"] })
            } else {
                let names: Vec<&str> = pricing["plans"].as_array().into_iter().flatten().filter_map(|p| p["plan"].as_str()).collect();
                return Err(ZettaError::usage(format!("Unknown plan \"{query}\". 3D plans: {}. Agent plans (--agent): {agent_names}.", names.join(", "))));
            }
        }
    };
    let link = client.post("/billing/checkout", Req::body(json!({ "priceId": item["priceId"] })).once())?;
    Ok(json!({ "url": link["url"], "opened": false, "item": item }))
}

pub fn portal(client: &Client) -> ZResult<Value> {
    require_session(client, "The billing portal")?;
    let link = client.post("/billing/portal", Req::body(json!({})).once())?;
    Ok(json!({ "url": link["url"], "opened": false }))
}

/// `z3d zetta billing …`.
pub fn run_billing(profile: Option<&str>, cmd: BillingCommand, out: Out) -> ZResult<u8> {
    match cmd {
        BillingCommand::Plans => {
            let v = plans(&Client::anonymous(Profile::pick(profile)?))?;
            out.result(&v, || {
                let mut lines = vec!["3D plans:".to_string()];
                for p in v["plans"].as_array().into_iter().flatten() {
                    lines.push(format!("  {:<10} {:<14} {:>10}/mo  {:>10}/yr  {} 3D credits/mo", p["plan"].as_str().unwrap_or(""), p["name"].as_str().unwrap_or(""), p["monthly"]["price"].as_str().unwrap_or("-"), p["yearly"]["price"].as_str().unwrap_or("-"), p["threeDCredits"]));
                }
                lines.push("Credit packs (one-time, on top of a plan):".into());
                for k in v["creditPacks"].as_array().into_iter().flatten() {
                    lines.push(format!("  {} credits  {}", k["credits"], k["price"].as_str().unwrap_or("")));
                }
                if v["agentPlans"].as_array().is_some_and(|a| !a.is_empty()) {
                    lines.push("Agent plans (AI time for the agents, monthly):".into());
                    for a in v["agentPlans"].as_array().into_iter().flatten() {
                        lines.push(format!("  {:<14} {} AI tokens/mo  {}/mo", a["name"].as_str().unwrap_or(""), a["aiTokens"], a["price"].as_str().unwrap_or("")));
                    }
                }
                lines.push("Buy: z3d zetta billing checkout <plan> [--yearly] · --pack <credits> · --agent <name>".into());
                lines.push("No plan yet? A trial code gives 10 days of Basic: z3d zetta account redeem <code>".into());
                lines.join("\n")
            });
        }
        BillingCommand::Subscription => {
            let v = subscription(&Client::connected(profile)?)?;
            out.result(&v, || pretty(&v));
        }
        BillingCommand::Checkout { plan, yearly, pack, agent } => {
            let v = checkout(&Client::connected(profile)?, plan.as_deref(), yearly, pack, agent.as_deref())?;
            out.result(&v, || format!("Open this link to pay for {} (payment happens there; z3d never sees a card):\n{}", v["item"]["name"].as_str().unwrap_or("it"), v["url"].as_str().unwrap_or("")));
        }
        BillingCommand::Portal => {
            let v = portal(&session_client(profile, "The billing portal")?)?;
            out.result(&v, || format!("Manage billing here:\n{}", v["url"].as_str().unwrap_or("")));
        }
    }
    Ok(exit::OK)
}

fn key_row(k: &Value) -> Value {
    json!({ "id": k["id"], "name": k["name"], "hint": k["hint"], "createdAt": k["createdAt"], "lastUsedAt": k["lastUsedAt"] })
}

/// `--key 12` or `--key ci`: an id as is, a name looked up among the live keys.
fn resolve_key(client: &Client, key: Option<&str>) -> ZResult<Option<u64>> {
    let Some(key) = key.map(str::trim) else { return Ok(None) };
    if let Ok(id) = key.parse::<u64>() {
        return Ok(Some(id));
    }
    let keys = list_keys(client)?;
    let lower = key.to_ascii_lowercase();
    keys.iter()
        .find(|k| k["name"].as_str().is_some_and(|n| n.to_ascii_lowercase() == lower) || k["hint"].as_str() == Some(key))
        .and_then(|k| k["id"].as_u64())
        .map(Some)
        .ok_or_else(|| ZettaError::usage(format!("No API key called \"{key}\". Keys: {}. Revoked keys are named by id.", keys.iter().map(|k| format!("{} (#{})", k["name"].as_str().unwrap_or("?"), k["id"])).collect::<Vec<_>>().join(", "))))
}

fn list_keys(client: &Client) -> ZResult<Vec<Value>> {
    Ok(client.get("/api-keys")?["apiKeys"].as_array().cloned().unwrap_or_default())
}

/// Makes a key; with `save`, keeps it as this profile's sign-in instead of returning it.
pub fn create_key(client: &Client, name: &str, save: bool) -> ZResult<Value> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(ZettaError::new("API_KEY_NAME_TOO_LONG", "A key's name says what it's for, 1 to 60 characters."));
    }
    let created = client.post("/api-keys", Req::body(json!({ "name": name })).once())?;
    let row = key_row(&created["apiKey"]);
    let key = created["key"].as_str().unwrap_or_default().to_string();
    if !save {
        return Ok(json!({ "apiKey": row, "key": key, "saved": false }));
    }
    let credential = Credential { token: key.clone(), kind: Kind::ApiKey, email: None, plan: None, expires_at: None, saved_at: credentials::now_rfc3339() };
    match credentials::save(&client.profile.name, &credential) {
        Ok(source) => Ok(json!({ "apiKey": row, "saved": true, "profile": client.profile.name, "storedIn": source.label() })),
        // The key exists now; losing it would waste one of the account's 10 slots. Show it instead.
        Err(e) => Ok(json!({ "apiKey": row, "key": key, "saved": false, "saveError": e.message })),
    }
}

/// `z3d zetta apikey …`.
pub fn run_apikey(client: &Client, cmd: ApiKeyCommand, out: Out) -> ZResult<u8> {
    require_session(client, "Managing API keys")?;
    match cmd {
        ApiKeyCommand::List => {
            let rows: Vec<Value> = list_keys(client)?.iter().map(key_row).collect();
            let v = json!({ "apiKeys": rows });
            out.result(&v, || {
                if rows.is_empty() {
                    return "No API keys yet. Make one with `z3d zetta apikey create <name>`.".into();
                }
                rows.iter().map(|k| format!("#{}  {}  {}  last used {}", k["id"], k["name"].as_str().unwrap_or(""), k["hint"].as_str().unwrap_or(""), k["lastUsedAt"].as_str().unwrap_or("never"))).collect::<Vec<_>>().join("\n")
            });
        }
        ApiKeyCommand::Create { name, save } => {
            let v = create_key(client, &name, save)?;
            out.result(&v, || {
                if v["saved"] == true {
                    format!("Created API key \"{}\" (#{}, {}) and saved it as this computer's Zetta sign-in ({}). It isn't shown. Managing keys and billing now need `z3d connect zetta` again.", v["apiKey"]["name"].as_str().unwrap_or(""), v["apiKey"]["id"], v["apiKey"]["hint"].as_str().unwrap_or(""), v["storedIn"].as_str().unwrap_or(""))
                } else {
                    format!("Created API key \"{}\" (#{}).\n\n  {}\n\nCopy it now: it won't be shown again. Use it as ZETTA_API_KEY, or save it on a machine with `z3d connect zetta --api-key`.", v["apiKey"]["name"].as_str().unwrap_or(""), v["apiKey"]["id"], v["key"].as_str().unwrap_or(""))
                }
            });
        }
        ApiKeyCommand::Revoke { id, yes } => {
            if !yes {
                return Err(ZettaError::usage(format!("Revoking key #{id} stops anything using it at once. Pass --yes to revoke it.")));
            }
            client.delete(&format!("/api-keys/{id}"))?;
            let v = json!({ "revoked": true, "id": id });
            out.result(&v, || format!("Revoked API key #{id}."));
        }
        ApiKeyCommand::Usage { key, days } => {
            let key_id = resolve_key(client, key.as_deref())?;
            let mut v = client.get_with("/api-keys/usage", Req::query(&[("keyId", key_id.map(|k| k.to_string())), ("days", days.map(|d| d.to_string()))]))?;
            v["keyId"] = json!(key_id);
            out.result(&v, || pretty(&v));
        }
        ApiKeyCommand::Logs { key, errors, before, limit } => {
            let key_id = resolve_key(client, key.as_deref())?;
            let page = client.get_with(
                "/api-keys/logs",
                Req::query(&[("keyId", key_id.map(|k| k.to_string())), ("before", before.map(|b| b.to_string())), ("limit", limit.map(|l| l.to_string())), ("errors", errors.then(|| "true".to_string()))]),
            )?;
            let names: Vec<(Value, String)> = page["keys"].as_array().into_iter().flatten().map(|k| (k["id"].clone(), if k["revoked"] == true { format!("{} (revoked)", k["name"].as_str().unwrap_or("")) } else { k["name"].as_str().unwrap_or("").to_string() })).collect();
            let requests: Vec<Value> = page["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| {
                    let made: Vec<String> = i["subjects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|s| match s["type"].as_str() {
                            Some("gen3d_post") => format!("asset:{}", s["id"]),
                            Some("gen2d_post") => format!("image:{}", s["id"]),
                            _ => format!("run:{}", s["id"]),
                        })
                        .collect();
                    let key = names.iter().find(|(id, _)| *id == i["apiKeyId"]).map(|(_, n)| n.clone()).unwrap_or_else(|| format!("#{}", i["apiKeyId"]));
                    json!({ "id": i["id"], "date": i["createdAt"], "keyId": i["apiKeyId"], "key": key, "method": i["method"], "path": i["path"], "route": i["route"], "status": i["statusCode"], "durationMs": i["durationMs"], "errorCode": i["errorCode"], "made": made, "aiTokens": i["aiTokens"] })
                })
                .collect();
            let v = json!({ "requests": requests, "nextCursor": page["nextCursor"] });
            out.result(&v, || pretty(&v));
        }
    }
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::super::testserver::{Route, TestServer};
    use super::*;

    fn me() -> Value {
        json!({ "user": { "id": 7, "email": "a@b.c", "paymentPlan": "creator", "subscriptionStatus": "active", "earlyAccess": false, "onboardingCompletedAt": null, "createdAt": "2026-01-01T00:00:00Z",
            "credits": { "threeD": { "monthly": 100, "purchased": 50, "bonusMonthly": 0, "bonus": 5 }, "ai": { "monthly": 1000, "purchased": 0, "bonusMonthly": 0, "bonus": 0 } } }, "onboardingBonus": 30 })
    }

    #[test]
    fn account_and_credits_read_the_signed_in_user() {
        let server = TestServer::start(vec![Route::json("GET", "/api/auth/me", me())]);
        let client = server.client();
        let shown = show(&client).unwrap();
        assert_eq!((shown["email"].as_str(), shown["plan"].as_str()), (Some("a@b.c"), Some("creator")));
        assert_eq!(shown["credits"]["threeD"]["total"], 155);
        let c = credits(&client).unwrap();
        assert_eq!((c["canSpend"].as_bool(), c["ai"]["total"].as_i64()), (Some(true), Some(1000)));
    }

    #[test]
    fn usage_pages_and_breakdowns() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/billing/usage", json!({ "entries": [{ "id": 1, "createdAt": "x", "meter": "three_d_credit", "entryType": "charge", "amount": -42, "operationType": "textured", "origin": "z3d", "subjectType": "gen3d_post", "subjectId": 9 }], "nextCursor": "c2" })).times(1),
            Route::json("GET", "/api/billing/usage", json!({ "entries": [], "nextCursor": null })),
            Route::json("GET", "/api/billing/usage/breakdown", json!({ "meter": "ai_token", "since": "2026-11-01", "total": 9, "byOperation": [{ "operationType": "asset_tagging", "amount": 9, "count": 1 }], "byTier": [] })),
        ]);
        let client = server.client();
        let all = usage(&client, Some("credits"), false, None, None, true).unwrap();
        assert_eq!((all["entries"][0]["subject"].as_str(), all["entries"][0]["meter"].as_str(), all["nextCursor"].is_null()), (Some("gen3d_post:9"), Some("3d_credits"), true));
        let pages: Vec<String> = server.requests().iter().filter(|s| s.path() == "/api/billing/usage").map(|s| s.target.clone()).collect();
        assert_eq!(pages, ["/api/billing/usage?limit=25&meter=three_d_credit", "/api/billing/usage?limit=25&before=c2&meter=three_d_credit"]);
        let b = usage(&client, Some("ai-tokens"), true, None, None, false).unwrap();
        assert_eq!((b["meter"].as_str(), b["byOperation"][0]["operation"].as_str()), (Some("ai_tokens"), Some("asset_tagging")));
        assert_eq!(server.last("GET", "/api/billing/usage/breakdown").unwrap().target, "/api/billing/usage/breakdown?meter=ai_token");
        assert_eq!(usage(&client, None, true, Some(5), None, false).unwrap_err().code, "USAGE");
    }

    #[test]
    fn catalog_calls() {
        let server = TestServer::start(vec![
            Route::json("GET", "/api/3d/entitlements", json!({ "plan": "basic", "entitlements": { "allowsPrivateGenerations": true, "allowsZettaN25": true, "allowsZettaNp1": false, "allowsLowPoly": true, "maxFaceCount": 200000, "concurrency": { "total": 3 } } })),
            Route::json("GET", "/api/2d/entitlements", json!({ "entitlements": { "allowsImageEditing": true, "allows4kImages": false, "allowsProImageModel": true } })),
            Route::json("GET", "/api/3d/pricing", json!({ "items": [{ "code": "textured", "kind": "base", "label": "Textured", "credits": 30, "model": "n25" }] })),
            Route::json("GET", "/api/2d/models", json!({ "models": [{ "id": "m-fast", "label": "Flash", "resolutions": ["1K"] }, { "id": "m-x", "label": "Something", "locked": true }], "default": "m-fast" })),
        ]);
        let client = server.client();
        let e = entitlements(&client).unwrap();
        assert_eq!((e["threeD"]["generate"].as_bool(), e["threeD"]["engines"]["np1"].as_bool(), e["threeD"]["maxConcurrentJobs"].as_i64(), e["images"]["proEngine"].as_bool()), (Some(true), Some(false), Some(3), Some(true)));
        assert_eq!(pricing(&client).unwrap()["items"][0]["engineLabel"], "Zetta N2.5");
        let images = image_engines(&client).unwrap();
        assert_eq!((images["imageEngines"][0]["name"].as_str(), images["imageEngines"][0]["default"].as_bool(), images["imageEngines"][1]["name"].as_str()), (Some("flash"), Some(true), Some("image-1")));
        let table = engines_table();
        assert_eq!((table["generate"][0]["flag"].as_str(), table["generate"][0]["default"].as_bool()), (Some("n3"), Some(true)));
        assert!(table["generate"].as_array().is_some_and(|g| g.iter().any(|e| e["flag"] == "n2" && e["freeDefault"] == true)));
        // A free account: every account generates, N2 is open, the picture allowance shows.
        assert_eq!(e["threeD"]["engines"]["n2"], true);
        assert!(table["refine"].as_array().is_some_and(|r| r.iter().any(|t| t["tool"] == "rig")));
    }

    #[test]
    fn checkout_gives_a_link_for_the_named_thing() {
        let pricing = json!({ "plans": [{ "plan": "creator", "name": "Creator", "monthly": { "id": "price_cm", "amount": 2900, "currency": "eur" }, "yearly": { "id": "price_cy", "amount": 29000, "currency": "eur" } }],
            "creditPacks": [{ "name": "1,000 credits", "credits": 1000, "amount": 1000, "currency": "eur", "priceId": "price_p1k" }],
            "aiAddOns": [{ "name": "Agent - Plus", "aiTokens": 5000000, "amount": 1900, "currency": "eur", "priceId": "price_ap", "interval": "month" }] });
        let server = TestServer::start(vec![Route::json("GET", "/api/pricing", pricing), Route::json("POST", "/api/billing/checkout", json!({ "url": "https://checkout.example/session/1" }))]);
        let client = server.client();
        let v = checkout(&client, Some("creator"), true, None, None).unwrap();
        assert_eq!((v["url"].as_str(), v["item"]["priceId"].as_str()), (Some("https://checkout.example/session/1"), Some("price_cy")));
        assert_eq!(server.last("POST", "/api/billing/checkout").unwrap().json()["priceId"], "price_cy");
        assert_eq!(checkout(&client, None, false, Some(1000), None).unwrap()["item"]["priceId"], "price_p1k");
        assert_eq!(checkout(&client, None, false, None, Some("plus")).unwrap()["item"]["name"], "Agent Plus");
        assert_eq!(checkout(&client, Some("creator"), false, Some(1000), None).unwrap_err().code, "USAGE");
        assert!(checkout(&client, Some("gold"), false, None, None).unwrap_err().message.contains("creator"));
        // The public price list goes without the sign-in.
        assert_eq!(server.last("GET", "/api/pricing").unwrap().header("authorization"), None);
        assert_eq!(plans(&client).unwrap()["agentPlans"][0]["name"], "Agent Plus");
    }

    #[test]
    fn a_new_key_is_shown_once_and_keys_are_found_by_name() {
        let server = TestServer::start(vec![
            Route::json("POST", "/api/api-keys", json!({ "key": "zk_live_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq", "apiKey": { "id": 12, "name": "ci", "hint": "zk_live_ABCD…rstu", "createdAt": "x", "lastUsedAt": null } })),
            Route::json("GET", "/api/api-keys", json!({ "apiKeys": [{ "id": 12, "name": "ci", "hint": "zk_live_ABCD…rstu" }] })),
            Route::json("GET", "/api/api-keys/usage", json!({ "requests": 3 })),
        ]);
        let client = server.client();
        let made = create_key(&client, "ci", false).unwrap();
        assert_eq!((made["key"].as_str().map(str::len), made["saved"].as_bool(), made["apiKey"]["id"].as_i64()), (Some(51), Some(false), Some(12)));
        assert_eq!(server.last("POST", "/api/api-keys").unwrap().json(), json!({ "name": "ci" }));
        assert_eq!(resolve_key(&client, Some("CI")).unwrap(), Some(12));
        assert_eq!(resolve_key(&client, Some("12")).unwrap(), Some(12));
        assert!(resolve_key(&client, Some("nope")).is_err());
        // Key management refuses an API key before any request.
        let keyed = Client::with_token(server.profile(), "zk_live_xxxxxxxxxxxxxxxxxxxx");
        assert_eq!(run_apikey(&keyed, ApiKeyCommand::List, Out { json: true }).unwrap_err().code, "API_KEY_NOT_ALLOWED");
    }
}
