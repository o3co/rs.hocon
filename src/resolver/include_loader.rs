use crate::depth::{document_too_deep, MAX_DOCUMENT_DEPTH};
use crate::error::{ResolveError, ResolveErrorKind};
use crate::value::HoconValue;
use std::fs;

use super::types::{IncludeKey, InternalResolveOptions};

/// What an include reads: a parsed HOCON (or JSON) document with the
/// options its own includes resolve against, or a `.properties` file's
/// values. The include loader finds, reads and parses; the structure builder
/// turns a source into its tree.
pub(crate) enum Source {
    Ast(crate::parser::AstNode, Box<InternalResolveOptions>),
    Properties(indexmap::IndexMap<String, HoconValue>),
}

/// The sources an `include` reads, in the order they merge (a later one
/// on top): one file, or for a path without an extension each of its
/// `.properties`, `.json` and `.conf` that exists. None for a missing
/// optional include. `level` is how deep the included keys go, from the root
/// of the outermost document: each file is held to the nesting limit from
/// there.
pub(crate) fn load_include_sources(
    include_path: &str,
    required: bool,
    is_file: bool,
    level: usize,
    line: usize,
    col: usize,
    opts: &InternalResolveOptions,
) -> Result<Vec<Source>, ResolveError> {
    // file() includes resolve relative to CWD (or as absolute), NOT relative
    // to the including file's directory.  Bare includes use the including
    // file's base_dir (falling back to CWD when there is none).
    let base = if is_file {
        std::env::current_dir().unwrap_or_default()
    } else {
        match &opts.base_dir {
            Some(dir) => dir.clone(),
            None => std::env::current_dir().unwrap_or_default(),
        }
    };

    let abs_path = base.join(include_path);

    let has_extension = abs_path.extension().is_some();

    if has_extension {
        // Exact path: try only this candidate, silently ignore if file not found (unless required)
        return match load_single_include(&abs_path, level, opts) {
            Ok(src) => Ok(vec![src]),
            Err(_) if !abs_path.exists() => {
                if required {
                    return Err(ResolveError {
                        kind: ResolveErrorKind::Other,
                        message: format!("required include file not found: {}", abs_path.display()),
                        path: abs_path.display().to_string(),
                        line,
                        col,
                    });
                }
                Ok(Vec::new())
            }
            Err(e) => Err(e),
        };
    }

    // No extension: probe and merge in .properties, .json, .conf order; later merges win, so .conf has highest precedence
    let extensions = ["properties", "json", "conf"];
    let mut found = Vec::new();
    for ext in &extensions {
        let candidate = abs_path.with_extension(ext);
        match load_single_include(&candidate, level, opts) {
            Ok(src) => found.push(src),
            Err(e) => {
                if candidate.exists() {
                    // File exists but parsing failed — propagate the error
                    return Err(e);
                }
                // File not found — try next extension
            }
        }
    }

    if !found.is_empty() {
        Ok(found)
    } else if required {
        Err(ResolveError {
            kind: ResolveErrorKind::Other,
            message: format!("required include file not found: {}", abs_path.display()),
            path: abs_path.display().to_string(),
            line,
            col,
        })
    } else {
        // Missing includes silently ignored per HOCON spec
        Ok(Vec::new())
    }
}

/// The path that identifies an included file in the include stack: its real
/// directory plus the file name as written, so that a cycle through `..`
/// (`sub/../sub/b.conf`) or a linked directory meets the same entry again.
/// The file name is not followed if it is a link: a linked file resolves its
/// own includes against the directory the link is in, so it can end where the
/// file it points to does not. A chain always ends, because there are only so
/// many real directories and names.
fn include_identity(candidate: &std::path::Path) -> std::path::PathBuf {
    let (Some(dir), Some(name)) = (candidate.parent(), candidate.file_name()) else {
        return candidate.to_path_buf();
    };
    match fs::canonicalize(dir) {
        Ok(dir) => dir.join(name),
        // No such directory: reading the file fails right after.
        Err(_) => candidate.to_path_buf(),
    }
}

/// How many objects nest in a `.properties` file's values: at most one per
/// key segment, which the reader caps.
fn levels(v: &HoconValue) -> usize {
    match v {
        HoconValue::Object(fields) => 1 + fields.values().map(levels).max().unwrap_or(0),
        _ => 0,
    }
}

fn load_single_include(
    candidate: &std::path::Path,
    level: usize,
    opts: &InternalResolveOptions,
) -> Result<Source, ResolveError> {
    // Circular include detection — check against IncludeKey::Path entries
    let candidate_key = IncludeKey::Path(include_identity(candidate));
    if opts.include_stack.contains(&candidate_key) {
        return Err(ResolveError {
            kind: ResolveErrorKind::Other,
            message: format!("circular include: {}", candidate.display()),
            path: candidate.display().to_string(),
            line: 0,
            col: 0,
        });
    }

    let content = fs::read_to_string(candidate).map_err(|e| ResolveError {
        kind: ResolveErrorKind::Other,
        message: format!("failed to read {}: {}", candidate.display(), e),
        path: candidate.display().to_string(),
        line: 0,
        col: 0,
    })?;

    // Handle .properties files specially
    if candidate.extension().and_then(|e| e.to_str()) == Some("properties") {
        let hv = crate::properties::properties_to_hocon(&content).map_err(|e| ResolveError {
            kind: ResolveErrorKind::Other,
            message: format!("failed to parse {}: {}", candidate.display(), e),
            path: candidate.display().to_string(),
            line: 0,
            col: 0,
        })?;
        // The object itself is `level`, where its keys go.
        if level - 1 + levels(&hv) > MAX_DOCUMENT_DEPTH {
            return Err(ResolveError {
                kind: ResolveErrorKind::Other,
                message: document_too_deep(),
                path: candidate.display().to_string(),
                line: 0,
                col: 0,
            });
        }
        if let HoconValue::Object(fields) = hv {
            return Ok(Source::Properties(fields));
        }
        return Ok(Source::Properties(indexmap::IndexMap::new()));
    }

    let tokens = crate::lexer::tokenize(&content).map_err(|e| ResolveError {
        kind: ResolveErrorKind::Other,
        message: e.message,
        path: candidate.display().to_string(),
        line: e.line,
        col: e.col,
    })?;

    // S3.1 (corrected, xx.hocon E10): an empty / whitespace-only / comment-only
    // included file is a valid empty document — `parse_tokens` yields an empty
    // object AST contributing `{}`. The former #105 Lightbend-compat carve-out
    // is now simply the rule, uniform with top-level parses (src/lib.rs) and
    // E11 package includes.
    let ast = crate::parser::parse_included(&tokens, level).map_err(|e| ResolveError {
        kind: ResolveErrorKind::Other,
        message: e.message,
        path: candidate.display().to_string(),
        line: e.line,
        col: e.col,
    })?;
    // S14b.1 (HOCON.md L993-994): an included file must contain an object, not
    // an array. The document is valid syntax (S3.5) — surface the type
    // constraint as a ResolveError naming THIS file. Checking the AST at the
    // parse site means nested include chains name the innermost file that
    // actually has the array root.
    if let crate::parser::AstNode::Array { pos, .. } = &ast {
        // The included-source identity lives in `path` (Display prints it);
        // keeping it out of the message avoids the path rendering twice.
        return Err(ResolveError {
            kind: ResolveErrorKind::Other,
            message: "included file has array at file root — an included file must contain an object, not an array (HOCON.md L993-994)".to_string(),
            path: candidate.display().to_string(),
            line: pos.line,
            col: pos.col,
        });
    }

    let mut child_opts = InternalResolveOptions::new(opts.env.clone());
    if let Some(parent) = candidate.parent() {
        child_opts = child_opts.with_base_dir(parent.to_path_buf());
    }
    child_opts.include_stack = opts.include_stack.clone();
    child_opts.include_stack.push(candidate_key);
    #[cfg(feature = "include-package")]
    {
        child_opts.package_registry = opts.package_registry.clone();
    }

    Ok(Source::Ast(ast, Box::new(child_opts)))
}

/// The source a `package(...)` include reads (E11): the registered content
/// of `(identifier, file)`, parsed. Cycle detection uses
/// `IncludeKey::Package { identifier, file }` (E11 decision 8).
#[cfg(feature = "include-package")]
pub(crate) fn load_package_source(
    identifier: &str,
    file: &str,
    required: bool,
    level: usize,
    line: usize,
    col: usize,
    opts: &InternalResolveOptions,
) -> Result<Source, ResolveError> {
    // Cycle detection (E11 decision 8)
    let key = IncludeKey::Package {
        identifier: identifier.to_string(),
        file: file.to_string(),
    };
    if opts.include_stack.contains(&key) {
        return Err(ResolveError {
            kind: ResolveErrorKind::Other,
            message: format!("circular package include: ({:?}, {:?})", identifier, file),
            path: format!("package({:?}, {:?})", identifier, file),
            line,
            col,
        });
    }

    // Registry lookup (E11 decision 4)
    // Borrow &str from the Arc-owned map to avoid cloning the content String on every
    // include call — tokenize/parse work on &str, so no owned copy is needed here.
    let content: &str = match opts
        .package_registry
        .get(&(identifier.to_string(), file.to_string()))
    {
        Some(c) => c.as_str(),
        None => {
            let _ = required; // required semantics: miss is always an error for package includes
            return Err(ResolveError {
                kind: ResolveErrorKind::Other,
                message: format!(
                    "include package not found: ({:?}, {:?}) — was Parser::register_package called?",
                    identifier, file
                ),
                path: format!("package({:?}, {:?})", identifier, file),
                line,
                col,
            });
        }
    };

    // S3.1 (corrected, xx.hocon E10): empty registered content parses to `{}`
    // naturally via `parse_tokens` — same uniform rule as top-level parses and
    // file includes (E11 decision 4 note: empty content is not an error).
    let tokens = crate::lexer::tokenize(content).map_err(|e| ResolveError {
        kind: ResolveErrorKind::Other,
        message: e.message,
        path: format!("package({:?}, {:?})", identifier, file),
        line: e.line,
        col: e.col,
    })?;

    let ast = crate::parser::parse_included(&tokens, level).map_err(|e| ResolveError {
        kind: ResolveErrorKind::Other,
        message: e.message,
        path: format!("package({:?}, {:?})", identifier, file),
        line: e.line,
        col: e.col,
    })?;
    // S14b.1: registered package content with an array root — same type
    // constraint as file includes, naming the package source (checked at the
    // parse site so nested chains name the innermost source).
    if let crate::parser::AstNode::Array { pos, .. } = &ast {
        // Same as the file-include variant: identity in `path` only.
        return Err(ResolveError {
            kind: ResolveErrorKind::Other,
            message: "included file has array at file root — an included file must contain an object, not an array (HOCON.md L993-994)".to_string(),
            path: format!("package({:?}, {:?})", identifier, file),
            line: pos.line,
            col: pos.col,
        });
    }

    // Build child ResolveOptions: inherit env + registry; push cycle key
    let mut child_opts = InternalResolveOptions::new(opts.env.clone());
    child_opts.package_registry = opts.package_registry.clone();
    // No base_dir for package includes (content is in-memory, not filesystem)
    child_opts.include_stack = opts.include_stack.clone();
    child_opts.include_stack.push(key);

    Ok(Source::Ast(ast, Box::new(child_opts)))
}
