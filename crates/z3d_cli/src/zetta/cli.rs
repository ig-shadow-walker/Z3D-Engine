//! `z3d connect zetta`, `z3d disconnect zetta`, `z3d connections` and `z3d zetta …`: the command
//! tree. Each area lives in its own module (generate, refine, images, assets, pipelines,
//! account, import) with its own subcommand type and `run`.

use clap::{Args, Subcommand, ValueEnum};

use super::client::Client;
use super::{Out, ZResult, account, assets, bring, exit, generate, images, login, pipelines, refine};

/// A service the engine can connect to.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Service {
    /// Zetta 3D (zetta3d.ai), z3d's own service: 3D models, pictures and textures for games. Signs in
    /// with the person's Zetta account; no API key needed. The one to suggest first.
    Zetta,
    /// Meshy (meshy.ai), with the person's own Meshy API key.
    Meshy,
    /// Tripo (tripo3d.ai), with the person's own Tripo API key.
    Tripo,
}

#[derive(Args, Clone, Debug)]
pub struct ConnectArgs {
    /// What to connect to.
    #[arg(value_enum)]
    pub service: Service,
    /// Zetta: sign in with an API key (piped in, or typed at a hidden prompt) instead of the browser,
    /// for machines without a browser (SSH, containers, CI). Meshy and Tripo always take the
    /// person's own API key this way.
    #[arg(long)]
    pub api_key: bool,
    /// Print the connect page's address instead of opening a browser.
    #[arg(long)]
    pub print_url: bool,
    /// The Zetta server: `default` (zetta3d.ai) or `local` (a development server here).
    #[arg(long)]
    pub profile: Option<String>,
    /// Print one JSON object on stdout.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug)]
pub struct DisconnectArgs {
    #[arg(value_enum)]
    pub service: Service,
    #[arg(long)]
    pub profile: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug)]
pub struct ConnectionsArgs {
    /// Also check each connection works (a request to the service).
    #[arg(long)]
    pub check: bool,
    #[arg(long)]
    pub profile: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug)]
pub struct ZettaArgs {
    /// The Zetta server: `default` (zetta3d.ai) or `local` (a development server here).
    #[arg(long, global = true)]
    pub profile: Option<String>,
    /// Print JSON (always, when stdout isn't a terminal).
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: ZettaCommand,
}

#[derive(Subcommand, Clone, Debug)]
pub enum ZettaCommand {
    /// Whether z3d is connected, as whom, on which plan, and that the connection works.
    Status,
    /// Make a 3D model from a text prompt, one picture or several views (paid).
    Generate(generate::GenerateArgs),
    /// Change a model: retopology, segmentation, UVs, texturing, rigging, format conversion (paid).
    Refine {
        #[command(subcommand)]
        what: refine::RefineCommand,
    },
    /// Pictures: make, edit and combine them (concept art, references for 3D), remove backgrounds,
    /// and the image library.
    Image {
        #[command(subcommand)]
        what: images::ImageCommand,
    },
    /// The 3D library: list, wait for, download, tag, share, import, replace and delete models,
    /// texture maps, rig checks and AI tags.
    Asset {
        #[command(subcommand)]
        what: assets::AssetCommand,
    },
    /// Multi-step pipelines: write, check, draft and save recipes; list, price and run them, alone
    /// or on a batch.
    Pipeline {
        #[command(subcommand)]
        what: pipelines::PipelineCommand,
    },
    /// Pipeline runs: wait for them, see their steps, give a draft its inputs, download their outputs.
    Run {
        #[command(subcommand)]
        what: pipelines::RunCommand,
    },
    /// The account: who, plan, credits, usage, connections, trial codes.
    Account {
        #[command(subcommand)]
        what: account::AccountCommand,
    },
    /// What's on offer: engines and their limits, what the plan allows, prices.
    Catalog {
        #[command(subcommand)]
        what: account::CatalogCommand,
    },
    /// Plans and credit packs, and links to buy them or manage the subscription (z3d never sees a card).
    Billing {
        #[command(subcommand)]
        what: account::BillingCommand,
    },
    /// API keys for machines without a browser (needs the browser sign-in).
    Apikey {
        #[command(subcommand)]
        what: account::ApiKeyCommand,
    },
    /// Bring a model into the game in this folder: a library item (downloaded) or a local file,
    /// sized, grounded and facing forward, with a note of how it was made.
    Import(bring::ImportArgs),
}

/// `z3d connect`.
pub fn connect(args: ConnectArgs) -> u8 {
    let out = Out::new(args.json);
    match args.service {
        Service::Zetta => super::finish(out, login::connect(args.profile.as_deref(), args.api_key, args.print_url, out)),
        Service::Meshy => super::finish(out, crate::providers::connect(crate::providers::Provider::Meshy, out)),
        Service::Tripo => super::finish(out, crate::providers::connect(crate::providers::Provider::Tripo, out)),
    }
}

/// `z3d disconnect`.
pub fn disconnect(args: DisconnectArgs) -> u8 {
    let out = Out::new(args.json);
    match args.service {
        Service::Zetta => super::finish(out, login::disconnect(args.profile.as_deref(), out)),
        Service::Meshy => super::finish(out, crate::providers::disconnect(crate::providers::Provider::Meshy, out)),
        Service::Tripo => super::finish(out, crate::providers::disconnect(crate::providers::Provider::Tripo, out)),
    }
}

/// `z3d connections`.
pub fn connections(args: ConnectionsArgs) -> u8 {
    let out = Out::new(args.json);
    super::finish(out, login::connections(args.profile.as_deref(), args.check, out))
}

/// `z3d zetta …`.
pub fn run(args: ZettaArgs) -> u8 {
    let out = Out::new(args.json);
    let profile = args.profile.as_deref();
    let result: ZResult<u8> = (|| match args.command {
        ZettaCommand::Status => {
            let value = login::status_value(profile, true)?;
            out.result(&value, || super::pretty(&value));
            Ok(if value["connected"] == true && value["working"] != false { exit::OK } else { exit::AUTH })
        }
        ZettaCommand::Generate(a) => generate::run(&Client::connected(profile)?, a, out),
        ZettaCommand::Refine { what } => refine::run(&Client::connected(profile)?, what, out),
        ZettaCommand::Image { what } => images::run(&Client::connected(profile)?, what, out),
        ZettaCommand::Asset { what } => assets::run(&Client::connected(profile)?, what, out),
        ZettaCommand::Pipeline { what } => pipelines::run_pipeline_command(profile, what, out),
        ZettaCommand::Run { what } => pipelines::run_run(&Client::connected(profile)?, what, out),
        ZettaCommand::Account { what } => account::run_account(profile, what, out),
        ZettaCommand::Catalog { what } => account::run_catalog(profile, what, out),
        ZettaCommand::Billing { what } => account::run_billing(profile, what, out),
        ZettaCommand::Apikey { what } => account::run_apikey(&Client::connected(profile)?, what, out),
        ZettaCommand::Import(a) => bring::run(profile, a, out),
    })();
    super::finish(out, result)
}
