//! The Zetta 3D connection: z3d's own client of the Zetta 3D API (the platform behind zetta3d.ai),
//! so agents can make 3D models, pictures and textures for a game, refine them, and pull them
//! from the person's library — when the person has connected their Zetta 3D account.
//!
//! It's optional: nothing else in z3d needs it. `z3d connect zetta` signs in through the browser
//! (the same connect page the Unity, Blender and Unreal plugins use, as client `z3d`) or with an
//! API key; `z3d zetta …` does everything else. Requests say they come from z3d
//! (`X-Zetta-Client: z3d`), so the account shows Z3D under its connections and its usage.
//!
//! Output follows the zetta CLI's contract, so the same habits work for agents: JSON on stdout,
//! every error as `{"error":{code,message,details,hint,exitCode}}` on stderr, and stable exit codes.

pub mod cli;
pub mod client;
pub mod credentials;
pub mod jobs;
pub mod login;
pub mod spend;
pub mod uploads;
#[cfg(test)]
pub mod testserver;

pub mod account;
pub mod assets;
pub mod generate;
pub mod images;
pub mod bring;
pub mod outfit;
pub mod pipelines;
pub mod recipe;
pub mod refine;

use std::fmt;
use std::io::{self, IsTerminal, Write};

use serde_json::{Value, json};

/// The client name the Zetta 3D API records requests under.
pub const CLIENT: &str = "z3d";

/// Exit codes, the same as the zetta CLI's.
pub mod exit {
    pub const OK: u8 = 0;
    pub const ERROR: u8 = 1;
    pub const USAGE: u8 = 2;
    pub const AUTH: u8 = 3;
    pub const ACCESS: u8 = 4;
    pub const CREDITS: u8 = 5;
    pub const NOT_FOUND: u8 = 6;
    pub const CONFLICT: u8 = 7;
    pub const RATE_LIMITED: u8 = 8;
    pub const JOB_FAILED: u8 = 9;
    pub const WAIT_TIMEOUT: u8 = 10;
    pub const NETWORK: u8 = 11;
}

/// Anything that went wrong talking to Zetta 3D, or before a request was made.
#[derive(Debug, Clone)]
pub struct ZettaError {
    /// A stable code: the server's own (PLAN_REQUIRED, INSUFFICIENT_CREDITS, ...) or one of ours.
    pub code: String,
    pub message: String,
    /// The HTTP status (0 when nothing reached the server).
    pub status: u16,
    pub details: Value,
    /// The next thing to do (a command, usually).
    pub hint: Option<String>,
}

impl ZettaError {
    pub fn new(code: &str, message: impl Into<String>) -> ZettaError {
        ZettaError { code: code.into(), message: message.into(), status: 0, details: json!({}), hint: None }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> ZettaError {
        self.hint = Some(hint.into());
        self
    }

    pub fn details(mut self, details: Value) -> ZettaError {
        self.details = details;
        self
    }

    /// A problem with the command's input (exit code 2).
    pub fn usage(message: impl Into<String>) -> ZettaError {
        ZettaError::new("USAGE", message)
    }

    pub fn exit_code(&self) -> u8 {
        match self.code.as_str() {
            "USAGE" | "VALIDATION_FAILED" | "BAD_REQUEST" | "INVALID_INPUT" | "BUILD_PROBLEMS" | "FILE_TOO_LARGE" | "UNSUPPORTED_FILE_TYPE" | "INVALID_IMAGE" | "FILE_NOT_FOUND" | "MODEL_CAPABILITY_UNSUPPORTED" | "PIPELINE_NOT_RUNNABLE"
            | "RUN_NEEDS_INPUT" | "UNKNOWN_PRICE" | "API_KEY_NAME_REQUIRED" | "API_KEY_NAME_TOO_LONG" | "NOT_A_GAME" => exit::USAGE,
            "NOT_LOGGED_IN" | "NOT_CONNECTED" | "NO_SESSION" | "INVALID_SESSION" | "UNAUTHORIZED" | "LOGIN_TIMEOUT" | "LOGIN_CANCELLED" | "INVALID_API_KEY" | "API_KEY_NOT_ALLOWED" | "NO_BROWSER" => exit::AUTH,
            "PLAN_REQUIRED" | "SPLAT_NOT_IN_API" | "PIPELINE_EDIT_NOT_ALLOWED" | "AI_ADD_ON_NEEDS_ACCOUNT" | "PLAN_CAPABILITY_REQUIRED" | "EARLY_ACCESS_REQUIRED" | "IMAGE_EDITING_REQUIRES_PLAN" | "IMAGE_4K_REQUIRES_PLAN"
            | "IMAGE_PRO_MODEL_REQUIRES_PLAN" | "FREE_IMAGES_USED" | "IMAGE_RESOLUTION_REQUIRES_PLAN" | "FORBIDDEN" => exit::ACCESS,
            "INSUFFICIENT_CREDITS" | "INSUFFICIENT_AI_TOKENS" | "SPEND_LIMIT" | "SPEND_NOT_CONFIRMED" => exit::CREDITS,
            "NOT_FOUND" | "API_KEY_NOT_FOUND" => exit::NOT_FOUND,
            "JOB_LIMIT_REACHED" | "GEN3D_NOT_READY" | "CONFLICT" | "IDEMPOTENCY_CONFLICT" | "ALREADY_RUNNING" => exit::CONFLICT,
            "RATE_LIMITED" => exit::RATE_LIMITED,
            "JOB_FAILED" | "RUN_FAILED" => exit::JOB_FAILED,
            "WAIT_TIMEOUT" => exit::WAIT_TIMEOUT,
            "NETWORK_ERROR" | "REQUEST_TIMEOUT" | "INVALID_RESPONSE" | "SERVER_ERROR" | "UPLOAD_FAILED" | "DOWNLOAD_FAILED" => exit::NETWORK,
            _ => match self.status {
                401 => exit::AUTH,
                402 => exit::CREDITS,
                403 => exit::ACCESS,
                404 => exit::NOT_FOUND,
                409 => exit::CONFLICT,
                429 => exit::RATE_LIMITED,
                400 | 422 => exit::USAGE,
                s if s >= 500 => exit::NETWORK,
                _ => exit::ERROR,
            },
        }
    }

    pub fn to_json(&self) -> Value {
        json!({ "error": { "code": self.code, "message": self.message, "status": self.status, "details": self.details, "hint": self.hint, "exitCode": self.exit_code() } })
    }
}

impl fmt::Display for ZettaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, "\n{hint}")?;
        }
        Ok(())
    }
}

impl From<std::io::Error> for ZettaError {
    fn from(e: std::io::Error) -> Self {
        ZettaError::new("IO_ERROR", e.to_string())
    }
}

pub type ZResult<T> = std::result::Result<T, ZettaError>;

/// How a command prints: JSON for agents and scripts (also whenever stdout isn't a terminal),
/// or readable text for a person.
#[derive(Clone, Copy, Debug)]
pub struct Out {
    pub json: bool,
}

impl Out {
    pub fn new(json: bool) -> Out {
        Out { json: json || !io::stdout().is_terminal() }
    }

    /// Prints a result: the JSON value, or `text` for a person.
    pub fn result(&self, value: &Value, text: impl FnOnce() -> String) {
        let mut stdout = io::stdout().lock();
        if self.json {
            let _ = writeln!(stdout, "{value}");
        } else {
            let _ = writeln!(stdout, "{}", text());
        }
    }

    /// Prints a result already written as JSON (a recipe keeps its own key order, which a `Value`
    /// would sort), or `text` for a person.
    pub fn result_raw(&self, json: &str, text: impl FnOnce() -> String) {
        let mut stdout = io::stdout().lock();
        if self.json {
            let _ = writeln!(stdout, "{json}");
        } else {
            let _ = writeln!(stdout, "{}", text());
        }
    }

    /// A line of progress (stderr, so stdout stays clean JSON).
    pub fn note(&self, line: &str) {
        let _ = writeln!(io::stderr(), "{line}");
    }

    /// Prints an error and returns its exit code.
    pub fn fail(&self, error: &ZettaError) -> u8 {
        if self.json {
            let _ = writeln!(io::stderr(), "{}", error.to_json());
        } else {
            let _ = writeln!(io::stderr(), "{error}");
        }
        error.exit_code()
    }
}

/// Runs a Zetta command and turns its outcome into an exit code.
pub fn finish(out: Out, result: ZResult<u8>) -> u8 {
    match result {
        Ok(code) => code,
        Err(e) => out.fail(&e),
    }
}

/// A short readable form of a JSON value for people (pretty JSON).
pub fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}
