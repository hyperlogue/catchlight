//! Anything the Editor can do, an agent can do. The native Editor's
//! workbench reaches a session only through protocol commands, or through
//! the replica the host's events install; and `catchlight-editor-cli` sends
//! every command through a subcommand of its own. The Python client's half
//! is `python/tests/test_parity.py`.
//!
//! Both halves read source with `syn`, outside `#[cfg(test)]` items. The
//! workbench names the editor host `host` wherever it holds it, as
//! `host`, `self.host` or `host()`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, Item, UseTree};

use crate::generate::source::{Source, serde_attrs, variant_wire};

/// Commands no subcommand sends, each with why. An agent still reaches
/// them through `request`, which does not count.
const INTERNAL: &[(&str, &str)] = &[];

/// The host's methods the workbench calls besides `handle` and
/// `handle_with`, each with why it is no way around a command.
const HOST_CALLS: &[(&str, &str)] = &[
    (
        "allow_runs",
        "lets a character job's run go on, on its own thread, once the command that \
         started it is answered; it reads and changes nothing",
    ),
    (
        "subscribe",
        "the host's events, which install each replica and tell the panels what changed",
    ),
    (
        "with_model_status",
        "installs a replica from the model the host's events say changed; the web's \
         replica reads the same through `model_get` and `session_get`",
    ),
    (
        "character_jobs",
        "the character-job panel reads the job record directly: the job and what its \
         units can do (`character_job_get`), its files and pictures \
         (`character_job_file_get`), and the run it watches until it ends \
         (`character_job_get` while `run` goes); every change it makes is a command",
    ),
    (
        "set_image_services",
        "tests put stand-ins in front of the paid image models",
    ),
];

/// What the workbench names from `catchlight_editor_server`, by the path's
/// first segment, each with why it is no way around a command.
const SERVER_ITEMS: &[(&str, &str)] = &[
    ("Editor", "the host itself, reached as `HOST_CALLS` says"),
    (
        "GrantedStorage",
        "makes the host, whose storage serves only folders the person hands over",
    ),
    (
        "ImageModel",
        "makes the host, with the person's image models and keys",
    ),
    (
        "DesignPreferences",
        "makes the host, with where the person's design preferences are kept",
    ),
    (
        "scene_panel",
        "the Form and Panel data types decoded from the scene_panel reply",
    ),
    ("Attachments", "a command's bytes"),
    ("Payload", "a reply's bytes"),
    (
        "EditorError",
        "the host's error, as the job reads return it",
    ),
    ("Subscription", "holds the host's events"),
    (
        "OnLaunch",
        "a later launch hands its session to this window",
    ),
    (
        "SessionStatus",
        "the replica: a session's state, as `session_get` answers it",
    ),
    (
        "model_query",
        "the replica answers replica queries from its own model as the host would",
    ),
    ("connection", "the agents' door, which serves the host"),
    ("launch", "the agents' door, which serves the host"),
    ("HttpOptions", "the agents' door, which serves the host"),
    ("bind_http", "the agents' door, which serves the host"),
    (
        "character_job",
        "the job record's types, words and prices, read as `HOST_CALLS` says",
    ),
    (
        "recent",
        "the person's recent projects, the Editor's own list; no session",
    ),
    (
        "split",
        "sorts a folder's file names into a job's attachment names; reads nothing",
    ),
    (
        "Unit",
        "a character job's unit, as `character_job_run` names one",
    ),
    (
        "MAX_COMMENT_IMAGES",
        "the host's limit on a comment's images",
    ),
    (
        "lanes_of",
        "reads a review clip's lanes, as `review_clip_get` answers them, into lanes the \
         player seeks through; reaches no session",
    ),
    (
        "user_state_dir",
        "finds the user's state folder, where the window keeps its own state; no session",
    ),
];

/// Where the workbench writes or removes files itself: the source file
/// under `src/`, its calls, and why.
const FILE_WRITES: &[(&str, &[&str], &str)] = &[
    (
        "panels/character_job/mod.rs",
        &["fs::write"],
        "saves a copy of a job's file where the person chose; `character-job copy` \
         is an agent's",
    ),
    (
        "panels/character_job/mod.rs",
        &["fs::remove_file"],
        "removes the Project it made a moment before for a character whose start \
         failed, which holds nothing else",
    ),
    (
        "panels/export.rs",
        &["save_with_format"],
        "writes the frame the window drew as a PNG where the person chose; \
         `preview_render` draws one for an agent",
    ),
    (
        "room/memory.rs",
        &[
            "fs::create_dir_all",
            "fs::remove_file",
            "fs::rename",
            "fs::write",
        ],
        "keeps the window's own state, such as manual mode, in the user's state \
         folder; no session",
    ),
    (
        "room/rounds.rs",
        &["fs::write"],
        "writes a version's `.clm`, read by `version_get`, where the person chose; \
         `version export` is an agent's",
    ),
];

/// How a command reaches the host: always allowed.
const COMMAND_CALLS: &[&str] = &["handle", "handle_with", "clone"];

const FS_WRITES: &[&str] = &[
    "write",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "rename",
    "copy",
    "create_dir",
    "create_dir_all",
    "hard_link",
];

const SERVER_CRATE: &str = "catchlight_editor_server";

/// Each `.rs` file under `dir`, sorted.
fn sources(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .collect::<std::io::Result<_>>()?;
    entries.sort_by_key(std::fs::DirEntry::path);
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            found.extend(sources(&path)?);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
    Ok(found)
}

fn parse(path: &Path) -> Result<syn::File> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    syn::parse_file(&text).with_context(|| format!("parsing {}", path.display()))
}

fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|cfg| cfg == "test")
    })
}

/// A macro's tokens as `proc_macro2` prints them, one token a word, for
/// what `syn` cannot read inside `vec![…]`, `format!(…)` and the like.
fn words(mac: &syn::Macro) -> Vec<String> {
    mac.tokens
        .to_string()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn segments(path: &syn::Path) -> Vec<String> {
    path.segments.iter().map(|s| s.ident.to_string()).collect()
}

/// Each `Command::X` and `EditOp::X` the CLI builds, by enum and variant.
#[derive(Default)]
struct Built {
    named: BTreeSet<(String, String)>,
}

impl Built {
    fn path(&mut self, path: &syn::Path) {
        if let [.., enumeration, variant] = segments(path).as_slice()
            && matches!(enumeration.as_str(), "Command" | "EditOp")
        {
            self.named.insert((enumeration.clone(), variant.clone()));
        }
    }
}

impl<'ast> Visit<'ast> for Built {
    fn visit_item(&mut self, item: &'ast Item) {
        if !is_test(item_attrs(item)) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if !is_test(&f.attrs) {
            visit::visit_impl_item_fn(self, f);
        }
    }

    fn visit_expr_struct(&mut self, e: &'ast syn::ExprStruct) {
        self.path(&e.path);
        visit::visit_expr_struct(self, e);
    }

    fn visit_expr_path(&mut self, e: &'ast syn::ExprPath) {
        self.path(&e.path);
        visit::visit_expr_path(self, e);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let words = words(mac);
        for at in words.windows(3) {
            if matches!(at[0].as_str(), "Command" | "EditOp") && at[1] == "::" {
                let variant: String = at[2]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                self.named.insert((at[0].clone(), variant));
            }
        }
        visit::visit_macro(self, mac);
    }
}

fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

/// The wire tag of each variant of the protocol enum `name`, by variant.
fn tags_of(source: &Source, name: &str) -> Result<BTreeMap<String, String>> {
    let Some(Item::Enum(found)) = source.items.get(name) else {
        bail!("the protocol source has no `{name}` enum");
    };
    let attrs = serde_attrs(&found.attrs, &format_args!("`{name}`"))?;
    found
        .variants
        .iter()
        .map(|v| {
            Ok((
                v.ident.to_string(),
                variant_wire(v, attrs.rename_all.as_deref())?,
            ))
        })
        .collect()
}

/// Every command tag with its variant, and the tags the CLI's own
/// subcommands send: a command, or the edit op of the same tag inside an
/// `edit_apply`.
fn cli_reach(root: &Path) -> Result<(BTreeMap<String, String>, BTreeSet<String>)> {
    let source = Source::read(
        &root.join("crates/catchlight-editor-protocol/src/lib.rs"),
        &[root.join("crates/catchlight-core/src/motion_response.rs")],
    )?;
    let commands = tags_of(&source, "Command")?;
    let ops = tags_of(&source, "EditOp")?;
    let mut built = Built::default();
    for path in sources(&root.join("crates/catchlight-editor-cli/src"))? {
        built.visit_file(&parse(&path)?);
    }
    let mut reached = BTreeSet::new();
    for (enumeration, variant) in &built.named {
        let table = if enumeration == "Command" {
            &commands
        } else {
            &ops
        };
        if let Some(tag) = table.get(variant) {
            reached.insert(tag.clone());
        }
    }
    let tags = commands
        .into_iter()
        .map(|(variant, tag)| (tag, variant))
        .collect();
    Ok((tags, reached))
}

/// What the CLI lacks: unreached commands not listed as internal, and
/// stale internal entries. Empty when nothing is wrong.
fn cli_gaps(
    tags: &BTreeMap<String, String>,
    reached: &BTreeSet<String>,
    internal: &[(&str, &str)],
) -> String {
    let mut out = String::new();
    let listed: BTreeSet<&str> = internal.iter().map(|(tag, _)| *tag).collect();
    let missing: Vec<_> = tags
        .iter()
        .filter(|(tag, _)| !reached.contains(*tag) && !listed.contains(tag.as_str()))
        .collect();
    if !missing.is_empty() {
        let _ = writeln!(
            out,
            "catchlight-editor-cli has no subcommand that sends these {} commands:",
            missing.len()
        );
        for (tag, variant) in missing {
            let _ = writeln!(out, "  {tag} (Command::{variant})");
        }
        let _ = writeln!(
            out,
            "Give each a subcommand, or list it in INTERNAL in crates/xtask/src/parity.rs \
             with why. `request` does not count."
        );
    }
    for tag in listed {
        if !tags.contains_key(tag) {
            let _ = writeln!(out, "INTERNAL lists {tag}, which is no command");
        } else if reached.contains(tag) {
            let _ = writeln!(
                out,
                "INTERNAL lists {tag}, which a subcommand now sends; take it off"
            );
        }
    }
    out
}

/// How the workbench reaches the host other than by a command, each by
/// the source files under `src/` that do it.
#[derive(Default)]
struct Reach {
    file: String,
    host_calls: BTreeMap<String, BTreeSet<String>>,
    server_items: BTreeMap<String, BTreeSet<String>>,
    writes: BTreeMap<(String, String), ()>,
}

impl Reach {
    fn host_call(&mut self, method: &str) {
        if !COMMAND_CALLS.contains(&method) {
            self.host_calls
                .entry(method.to_owned())
                .or_default()
                .insert(self.file.clone());
        }
    }

    fn server_item(&mut self, item: &str) {
        self.server_items
            .entry(item.to_owned())
            .or_default()
            .insert(self.file.clone());
    }

    fn write(&mut self, call: &str) {
        self.writes.insert((self.file.clone(), call.to_owned()), ());
    }

    fn server_use(&mut self, tree: &UseTree, under_server: bool) {
        match tree {
            UseTree::Path(p) if under_server => self.server_item(&p.ident.to_string()),
            UseTree::Path(p) => self.server_use(&p.tree, p.ident == SERVER_CRATE),
            UseTree::Name(n) if under_server => self.server_item(&n.ident.to_string()),
            UseTree::Rename(r) if under_server => self.server_item(&r.ident.to_string()),
            UseTree::Group(g) => {
                for tree in &g.items {
                    self.server_use(tree, under_server);
                }
            }
            _ => {}
        }
    }

    /// The same reaches in a macro's words.
    fn words(&mut self, words: &[String]) {
        for (at, word) in words.iter().enumerate() {
            let next = |n: usize| words.get(at + n).map_or("", String::as_str);
            if word == SERVER_CRATE && next(1) == "::" {
                self.server_item(&ident_start(next(2)));
            }
            if word == "fs" && next(1) == "::" && FS_WRITES.contains(&ident_start(next(2)).as_str())
            {
                self.write(&format!("fs::{}", ident_start(next(2))));
            }
            let method = match (word.as_str(), next(1), next(2)) {
                ("host", ".", method) => Some(method),
                ("host", "()", ".") => Some(next(3)),
                _ => None,
            };
            if let Some(method) = method {
                self.host_call(&ident_start(method));
            }
        }
    }
}

fn ident_start(word: &str) -> String {
    word.chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

/// `host`, `self.host`, `host()` or `self.host()`, cloned or borrowed.
fn is_host(expr: &Expr) -> bool {
    match expr {
        Expr::Path(p) => p.path.is_ident("host"),
        Expr::Field(f) => matches!(&f.member, syn::Member::Named(name) if name == "host"),
        Expr::MethodCall(m) if m.method == "host" => m.args.is_empty(),
        Expr::MethodCall(m) if m.method == "clone" => is_host(&m.receiver),
        Expr::Reference(r) => is_host(&r.expr),
        Expr::Paren(p) => is_host(&p.expr),
        _ => false,
    }
}

impl<'ast> Visit<'ast> for Reach {
    fn visit_item(&mut self, item: &'ast Item) {
        if !is_test(item_attrs(item)) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if !is_test(&f.attrs) {
            visit::visit_impl_item_fn(self, f);
        }
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.server_use(&item.tree, false);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if let [first, second, ..] = segments(path).as_slice()
            && first == SERVER_CRATE
        {
            self.server_item(second);
        }
        visit::visit_path(self, path);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if is_host(&call.receiver) {
            self.host_call(&call.method.to_string());
        }
        if call.method == "save_with_format" {
            self.write("save_with_format");
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*call.func {
            match segments(&p.path).as_slice() {
                [.., fs, f] if fs == "fs" && FS_WRITES.contains(&f.as_str()) => {
                    self.write(&format!("fs::{f}"));
                }
                [.., file, create] if file == "File" && create == "create" => {
                    self.write("File::create");
                }
                _ => {}
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.words(&words(mac));
        visit::visit_macro(self, mac);
    }
}

fn workbench_reach(root: &Path) -> Result<Reach> {
    let src = root.join("crates/catchlight-editor-workbench/src");
    let mut reach = Reach::default();
    for path in sources(&src)? {
        reach.file = path
            .strip_prefix(&src)?
            .to_string_lossy()
            .replace('\\', "/");
        reach.visit_file(&parse(&path)?);
    }
    Ok(reach)
}

/// Every reach no list names, and every listed reach nothing does any
/// more. Empty when nothing is wrong.
fn workbench_gaps(reach: &Reach) -> String {
    let mut out = String::new();
    let names = |list: &[(&'static str, &'static str)]| -> BTreeSet<&'static str> {
        list.iter().map(|(name, _)| *name).collect()
    };
    let unlisted = |found: &BTreeMap<String, BTreeSet<String>>, listed: &BTreeSet<&str>| {
        found
            .iter()
            .filter(|(name, _)| !listed.contains(name.as_str()))
            .map(|(name, files)| {
                let files: Vec<_> = files.iter().map(String::as_str).collect();
                format!("  {name}, in {}", files.join(", "))
            })
            .collect::<Vec<_>>()
    };
    let calls = names(HOST_CALLS);
    let items = names(SERVER_ITEMS);
    for (what, found, listed, list) in [
        (
            "calls these host methods besides `handle`",
            &reach.host_calls,
            &calls,
            "HOST_CALLS",
        ),
        (
            "names these items of catchlight_editor_server",
            &reach.server_items,
            &items,
            "SERVER_ITEMS",
        ),
    ] {
        let lines = unlisted(found, listed);
        if !lines.is_empty() {
            let _ = writeln!(out, "The workbench {what}:\n{}", lines.join("\n"));
            let _ = writeln!(
                out,
                "Send a protocol command instead, or list each in {list} in \
                 crates/xtask/src/parity.rs with why it is no way around one."
            );
        }
        for name in listed.iter().filter(|name| !found.contains_key(**name)) {
            let _ = writeln!(
                out,
                "{list} lists {name}, which the workbench no longer uses"
            );
        }
    }
    let listed: BTreeSet<(&str, &str)> = FILE_WRITES
        .iter()
        .flat_map(|(file, calls, _)| calls.iter().map(move |call| (*file, *call)))
        .collect();
    let unlisted: Vec<_> = reach
        .writes
        .keys()
        .filter(|(file, call)| !listed.contains(&(file.as_str(), call.as_str())))
        .map(|(file, call)| format!("  {call}, in {file}"))
        .collect();
    if !unlisted.is_empty() {
        let _ = writeln!(
            out,
            "The workbench writes files itself:\n{}\nSend a protocol command instead, or \
             list each in FILE_WRITES in crates/xtask/src/parity.rs with why.",
            unlisted.join("\n")
        );
    }
    for (file, call) in listed {
        if !reach
            .writes
            .contains_key(&(file.to_owned(), call.to_owned()))
        {
            let _ = writeln!(
                out,
                "FILE_WRITES lists {call} in {file}, which the workbench no longer does"
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        crate::workspace_root().expect("the workspace root")
    }

    #[test]
    fn every_command_has_a_subcommand_of_its_own() {
        let (tags, reached) = cli_reach(&root()).expect("the sources read");
        assert_eq!(
            tags.len(),
            catchlight_editor_protocol::COMMAND_KINDS.len(),
            "the protocol source reads as the compiled enum"
        );
        let gaps = cli_gaps(&tags, &reached, INTERNAL);
        assert!(gaps.is_empty(), "\n{gaps}");
    }

    #[test]
    fn the_workbench_reaches_sessions_only_through_commands() {
        let reach = workbench_reach(&root()).expect("the sources read");
        assert!(
            reach.host_calls.is_empty() || reach.host_calls.contains_key("subscribe"),
            "the host is found under its usual names"
        );
        let gaps = workbench_gaps(&reach);
        assert!(gaps.is_empty(), "\n{gaps}");
    }

    #[test]
    fn a_missing_command_and_a_stale_entry_are_named() {
        let tags: BTreeMap<String, String> = [
            ("node_add".to_owned(), "NodeAdd".to_owned()),
            ("node_delete".to_owned(), "NodeDelete".to_owned()),
        ]
        .into();
        let reached: BTreeSet<String> = ["node_delete".to_owned()].into();
        let gaps = cli_gaps(&tags, &reached, &[("node_delete", "why"), ("nope", "why")]);
        assert!(gaps.contains("  node_add (Command::NodeAdd)"), "{gaps}");
        assert!(
            gaps.contains("lists node_delete, which a subcommand"),
            "{gaps}"
        );
        assert!(gaps.contains("lists nope, which is no command"), "{gaps}");
    }

    #[test]
    fn a_host_call_a_server_item_and_a_write_are_found() {
        let file: syn::File = syn::parse_quote! {
            use catchlight_editor_server::{Editor, still::{self, render}};
            fn read(workbench: &Workbench, host: &Editor) {
                host.handle(request);
                workbench.host().with_model(session, |m| m.clone());
                let jobs = self.host.clone().character_jobs();
                tracing::warn!("{}", host.revision(session));
                std::fs::write(path, bytes);
                catchlight_editor_server::launch::post(url);
            }
            #[cfg(test)]
            mod tests {
                fn hidden(host: &Editor) { host.with_puppet(s, f); }
            }
        };
        let mut reach = Reach {
            file: "a.rs".into(),
            ..Reach::default()
        };
        reach.visit_file(&file);
        let calls: Vec<_> = reach.host_calls.keys().map(String::as_str).collect();
        assert_eq!(calls, ["character_jobs", "revision", "with_model"]);
        let items: Vec<_> = reach.server_items.keys().map(String::as_str).collect();
        assert_eq!(items, ["Editor", "launch", "still"]);
        assert!(
            reach
                .writes
                .contains_key(&("a.rs".into(), "fs::write".into()))
        );
    }

    #[test]
    fn a_command_built_in_a_macro_counts() {
        let file: syn::File = syn::parse_quote! {
            fn route() {
                remote.batch(vec![EditOp::BindingKeyInsert { session }]);
                Command::SessionList;
                send(Command::Undo { session, if_rev });
            }
            #[cfg(test)]
            fn only_in_tests() { Command::Redo { session, if_rev } }
        };
        let mut built = Built::default();
        built.visit_file(&file);
        let named: Vec<_> = built
            .named
            .iter()
            .map(|(e, v)| format!("{e}::{v}"))
            .collect();
        assert_eq!(
            named,
            [
                "Command::SessionList",
                "Command::Undo",
                "EditOp::BindingKeyInsert"
            ]
        );
    }
}
