use crate::error::ResolveError;
use crate::lexer::Segment;
use crate::numeric_array::numeric_object_to_array;
use crate::value::{HoconValue, ScalarValue};
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::types::{ResObj, ResolverValue, SubstPlaceholder};
use super::utils::{
    deep_merge_hocon_objects, lookup_path, segments_to_key, string_segments_to_key,
};

pub(crate) struct SubstitutionResolver<'a> {
    root: &'a ResObj,
    env: &'a HashMap<String, String>,
    resolving: HashSet<String>,
    cache: HashMap<String, HoconValue>,
    /// When false, env-var fallback in resolve_subst_inner is skipped.
    use_system_environment: bool,
    /// When true, missing mandatory substitutions yield Ok(None) instead of Err.
    allow_unresolved: bool,
    /// Path stack tracking the full dotted path of the field currently being
    /// assigned in `resolve_res_obj`.  Leaf keys are pushed on entry to each
    /// `for (key, val)` iteration and popped on exit, so nested objects build
    /// up the full path (e.g. `["foo", "a"]` while resolving `foo.a`).
    ///
    /// Used to tighten the self-ref detection: a substitution `${x}` whose
    /// found value contains a self-reference is only a true self-reference when
    /// the field we are assigning IS `x` (i.e., the joined path == subst key).
    ///
    /// Spec deviation: the S13a.13 spec ★1 decision #1 specified path-equality
    /// preservation for self-ref detection. Round-2 multi-agent-review surfaced
    /// a false-positive on external lookups (`a = ${?a}foo; b = ${a}`), so the
    /// criterion was tightened with this `is_owner` guard — strictly narrower
    /// than the original path-equality check. Spec amendment deferred to a
    /// follow-up xx.hocon PR (see Phase 6 #3f close-out notes).
    resolving_field_path: Vec<String>,
    /// The fields whose resolution is waiting for the current one: every
    /// `resolving_field_path` that [`Self::resolve_at`] set aside, outermost
    /// first. They are still being assigned, so a reference to one of them, or
    /// to something inside it, looks back just as it does from the current
    /// field.
    waiting_field_paths: Vec<Vec<String>>,
    /// S13a.12 recursion guard: field keys whose prior is currently being
    /// resolved through the prefix-self-ref branch. Saved priors are
    /// prefix-self-ref-free by the fold invariant; re-entry only happens on a
    /// shape the fold could not see through — it is reported as unresolvable
    /// instead of recursing forever.
    resolving_prefix_priors: HashSet<String>,
    /// rs.hocon#199 guard for the in-progress branch of `resolve_subst`, which
    /// resolves a key's saved prior while the key itself is in progress. See
    /// [`PriorReentry`]. Keyed by substitution key; one entry per enclosing
    /// resolution of that key's prior.
    prior_reentry: HashMap<String, Vec<PriorReentry>>,
    /// Longest substitution path in the document (segments). Only the first
    /// this-many elements of `resolving_field_path` can affect a resolution
    /// (the S13a.12 prefix branch and `is_owner` compare against a
    /// substitution's segments), so [`PriorReentry`] records only those.
    max_subst_len: usize,
    /// rs.hocon#199: value nodes substitutions may still produce before
    /// resolution fails. See [`VALUE_NODES_PER_SOURCE_NODE`].
    value_budget: usize,
    /// rs.hocon#199: times the [`PriorReentry`] guard refused a re-entry.
    /// The value budget only applies once this is non-zero.
    cuts: usize,
    /// Work left after the first cut (see [`POST_CUT_WORK`]).
    post_cut_work: usize,
    /// Work still allowed on saved previous values (see
    /// [`SAVED_WORK_CAP`]), and whether one is being resolved now.
    saved_work_left: usize,
    in_saved_value: bool,
    /// Substitutions and saved values resolved so far.
    lookups: usize,
    /// Current `resolve_subst` nesting depth (see [`POST_CUT_DEPTH`]).
    subst_depth: usize,
}

/// rs.hocon#203 review: work units allowed after the first cut. One unit per
/// `resolve_subst` call plus the source nodes of every prior or found subtree
/// cloned. A cut substitution resolves to nothing, which is never cached or
/// charged, so sibling references re-explored whole subtrees: a 4-line input
/// took 11 s of CPU with no value growth, and longer lines took days. The
/// most any corpus input with a cut used was ~10,800 calls.
const POST_CUT_WORK: usize = 5_000_000;
/// `resolve_subst` nesting allowed after the first cut: the guard's nesting
/// still grows roughly ×2 per key in a dense cycle (10 keys each referencing
/// all 10, written twice, overflowed the stack).
const POST_CUT_DEPTH: usize = 1_000;
/// Work that resolving saved previous values may take in one document. An
/// object merged over another one that holds a substitution keeps the lower one
/// as a saved value, which holds saved values of its own, so the ways to reach
/// them can double with every level of nesting. Each field and each
/// list element counts one, a field once more for every 16 levels it is deep;
/// a concatenation and a copied value count one for every
/// [`SAVED_NODES_PER_UNIT`] nodes. No document that loaded in a reasonable
/// time comes near it.
const SAVED_WORK_CAP: usize = 5_000_000;
const SAVED_NODES_PER_UNIT: usize = 4;
/// Upper bound on the value budget: `VALUE_NODES_PER_SOURCE_NODE × n` alone
/// let a padded or prior-heavy document reach gigabytes after a cut.
const VALUE_BUDGET_CAP: usize = 2_000_000;

/// Value nodes the resolver may clone into its cache, per node of the
/// document, once the [`PriorReentry`] guard has cut a cycle. The guard stops
/// every cycle, but a cycle through nested objects can still nest its value
/// exponentially before it does, and every resolved field is cloned into the
/// cache with all its descendants (an 8-line input spent tens of seconds
/// there). The budget only applies after a cut, and a cut only happens on an
/// input that overflowed the stack before the guard, so it changes no config
/// that loaded: an exponential but acyclic config (`a2 = {x = ${a1}, y =
/// ${a1}}`, …) or a deeply nested one is never charged. Interim, like the
/// guard (o3co/xx.hocon#67 / #125).
const VALUE_NODES_PER_SOURCE_NODE: usize = 10_000;

/// Weight of a resolved value for the value budget: its nodes, plus one per
/// 16 bytes of scalar text.
fn value_nodes(v: &HoconValue) -> usize {
    match v {
        HoconValue::Object(m) => {
            1 + m
                .iter()
                .map(|(k, v)| k.len() / 16 + value_nodes(v))
                .sum::<usize>()
        }
        HoconValue::Array(a) => 1 + a.iter().map(value_nodes).sum::<usize>(),
        // A string that doubles on every lap grows without adding nodes.
        HoconValue::Scalar(sv) => 1 + sv.raw.len() / 16,
        _ => 1,
    }
}

/// Nodes in the unresolved document, saved priors included, counted up to
/// about `limit`: priors are shared, so there can be far more ways to reach
/// one than there are nodes.
fn source_nodes_up_to(roots: Vec<&ResolverValue>, limit: usize) -> usize {
    let mut n = 0;
    let mut pending = roots;
    while let Some(v) = pending.pop() {
        n += 1;
        if n > limit {
            break;
        }
        match v {
            ResolverValue::Resolved(h) => n += value_nodes(h) - 1,
            ResolverValue::Subst(_) => {}
            ResolverValue::Concat(c) => pending.extend(&c.nodes),
            ResolverValue::UnresolvedArray(e) => pending.extend(e),
            ResolverValue::Obj(o) => {
                pending.extend(o.fields.values());
                pending.extend(o.prior_values.values().map(|p| &**p));
            }
        }
    }
    n
}

/// [`source_nodes_up_to`] with the only limit the post-cut work needs: one
/// past it is refused whatever the exact count.
fn source_nodes(v: &ResolverValue) -> usize {
    source_nodes_up_to(vec![v], POST_CUT_WORK)
}

/// The resolver state when a key's saved prior started resolving in the
/// in-progress branch of `resolve_subst`.
///
/// A prior can reach another in-progress key and resolve that key's prior,
/// which can come back to the first key. Re-entering a key's prior is legal
/// and usually terminates, because the keys entered in between take a
/// different branch the second time. But `a = ${?b}` / `b = ${?a}` written
/// twice re-entered in the same state and walked a → b → a … until the stack
/// overflowed (rs.hocon#199).
///
/// A re-entry whose state equals that of an enclosing resolution of the same
/// prior repeats it: that cycle cannot be broken, so the optional form is
/// nonexistent and the required form is an error, as in Lightbend. Any other
/// re-entry proceeds as before. The state is the in-progress set, the
/// S13a.12 prefix-prior guard set, and the field path up to the longest
/// substitution path (the prefix branch and `is_owner` never compare deeper
/// elements). There are finitely many such states, so the nesting is finite.
///
/// Two things that also steer a resolution are left out: the `scope` that
/// picks which prior is used, and the cache, which a cycle through nested
/// objects grows by a deeper key on every lap (a state including it would
/// never repeat). So "equal state" is not a proof of an equal computation.
/// The claim that no config that loaded changes rests on differential runs
/// (base vs. this guard over ~97,000 generated and corpus inputs, 0 changes),
/// not on a proof.
///
/// Interim guard; the full fix is the resolver redesign in o3co/xx.hocon#67 /
/// #125.
#[derive(PartialEq)]
struct PriorReentry {
    resolving: Vec<String>,
    prefix_priors: Vec<String>,
    field_path: Vec<String>,
}

fn sorted(set: &HashSet<String>) -> Vec<String> {
    let mut v: Vec<String> = set.iter().cloned().collect();
    v.sort_unstable();
    v
}

/// A value, and the object that holds (or held) it.
type Placed<'r> = (&'r ResObj, &'r ResolverValue);

/// [`lookup_path`], with the object the value was found in.
fn lookup_placed<'r>(obj: &'r ResObj, segments: &[Segment]) -> Option<Placed<'r>> {
    let (_, above) = segments.split_last()?;
    let parent = match above {
        [] => obj,
        _ => match lookup_path(obj, above)? {
            ResolverValue::Obj(parent) => parent,
            _ => return None,
        },
    };
    lookup_path(obj, segments).map(|v| (parent, v))
}

/// The values the field at `segments` had before its current one, newest
/// first, as far as the document tree saved them.
///
/// Always read from the root along the field's own path. A nested object the
/// reference happens to sit in can have a field of the same name, and that
/// field's history has nothing to do with this one.
fn previous_values<'r>(
    root: &'r ResObj,
    segments: &'r [Segment],
) -> impl Iterator<Item = Placed<'r>> {
    let mut saved = SavedValues {
        segments,
        pending: vec![(root, 0)],
        seen: HashSet::new(),
    }
    .peekable();
    let mut in_ancestors = Vec::new();
    if saved.peek().is_none() {
        // The field itself was only assigned once, but an object above it was
        // saved whole: use the field's value in there. When the field does
        // have saved values, that copy is one of them or the current value
        // over again, and reading it would apply `${self} x` twice.
        collect_in_saved_ancestors(root, segments, &mut in_ancestors);
    }
    saved.chain(in_ancestors)
}

/// The saved previous values of the field itself: in the document tree, then
/// in the saved copies of the objects above it. Lazy, since those copies hold
/// saved copies of their own and the first value nearly always settles it.
struct SavedValues<'r> {
    segments: &'r [Segment],
    /// Objects still to look in, the next one last, each with the index of the
    /// segment to look up there.
    pending: Vec<(&'r ResObj, usize)>,
    /// Shared saved objects already looked in.
    seen: HashSet<*const ResObj>,
}

impl<'r> Iterator for SavedValues<'r> {
    type Item = Placed<'r>;

    fn next(&mut self) -> Option<Placed<'r>> {
        while let Some((obj, i)) = self.pending.pop() {
            let name = self.segments.get(i)?.text.as_str();
            let saved = obj.prior_values.get(name).map(|p| &**p);
            if i + 1 == self.segments.len() {
                match saved {
                    Some(v) => return Some((obj, v)),
                    None => continue,
                }
            }
            for v in [saved, obj.fields.get(name)].into_iter().flatten() {
                if let ResolverValue::Obj(child) = v {
                    if self.seen.insert(child) {
                        self.pending.push((child, i + 1));
                    }
                }
            }
        }
        None
    }
}

/// The field's value in each saved copy of an object above it, nearest first.
fn collect_in_saved_ancestors<'r>(
    obj: &'r ResObj,
    segments: &[Segment],
    out: &mut Vec<Placed<'r>>,
) {
    let Some((head, tail)) = segments.split_first() else {
        return;
    };
    if tail.is_empty() {
        return;
    }
    let head = head.text.as_str();
    if let Some(ResolverValue::Obj(child)) = obj.fields.get(head) {
        collect_in_saved_ancestors(child, tail, out);
    }
    if let Some(ResolverValue::Obj(copy)) = obj.prior_values.get(head).map(|p| &**p) {
        out.extend(lookup_placed(copy, tail));
    }
}

/// Longest substitution path (in segments) anywhere in the document, priors
/// included. Each shared prior is visited once.
fn max_subst_len(root: &ResObj) -> usize {
    let mut longest = 0;
    let mut seen: HashSet<*const ResolverValue> = HashSet::new();
    let mut objects = vec![root];
    let mut values: Vec<&ResolverValue> = Vec::new();
    while let Some(o) = objects.pop() {
        values.extend(o.fields.values());
        values.extend(
            o.prior_values
                .values()
                .filter(|p| seen.insert(Arc::as_ptr(p)))
                .map(|p| &**p),
        );
        while let Some(v) = values.pop() {
            match v {
                ResolverValue::Subst(sp) => longest = longest.max(sp.segments.len()),
                ResolverValue::Concat(c) => values.extend(&c.nodes),
                ResolverValue::UnresolvedArray(elems) => values.extend(elems),
                ResolverValue::Obj(o) => objects.push(o),
                ResolverValue::Resolved(_) => {}
            }
        }
    }
    longest
}

impl<'a> SubstitutionResolver<'a> {
    pub fn new_with_opts(
        root: &'a ResObj,
        env: &'a HashMap<String, String>,
        use_system_environment: bool,
        allow_unresolved: bool,
    ) -> Self {
        SubstitutionResolver {
            root,
            env,
            resolving: HashSet::new(),
            cache: HashMap::new(),
            use_system_environment,
            allow_unresolved,
            resolving_field_path: Vec::new(),
            waiting_field_paths: Vec::new(),
            resolving_prefix_priors: HashSet::new(),
            prior_reentry: HashMap::new(),
            max_subst_len: max_subst_len(root),
            value_budget: (1 + source_nodes_up_to(
                root.fields
                    .values()
                    .chain(root.prior_values.values().map(|p| &**p))
                    .collect(),
                VALUE_BUDGET_CAP / VALUE_NODES_PER_SOURCE_NODE,
            ))
            .saturating_mul(VALUE_NODES_PER_SOURCE_NODE)
            .min(VALUE_BUDGET_CAP),
            cuts: 0,
            post_cut_work: POST_CUT_WORK,
            saved_work_left: SAVED_WORK_CAP,
            in_saved_value: false,
            lookups: 0,
            subst_depth: 0,
        }
    }

    pub fn resolve(&mut self) -> Result<HoconValue, ResolveError> {
        // `self.root: &'a ResObj` is already a shared reference with lifetime
        // 'a; copying the reference value (not cloning the underlying ResObj)
        // is enough to decouple the read of self.root from the &mut self
        // borrow that resolve_res_obj acquires. See issue #47.
        let root: &ResObj = self.root;
        self.resolve_res_obj(root)
    }

    fn resolve_res_obj(&mut self, obj: &ResObj) -> Result<HoconValue, ResolveError> {
        let mut result = IndexMap::new();
        for (key, val) in &obj.fields {
            if self.in_saved_value {
                // Every field builds its full key, so a deep one costs more.
                self.count_saved_work(1 + self.resolving_field_path.len() / 16)?;
            }
            let lookups_before = self.lookups;
            let mut merged_with_prior = false;
            self.resolving_field_path.push(key.clone());
            // Use the same escaping as segments_to_key / string_segments_to_key so
            // that a quoted key like `"a.b"` produces cache key `"a.b"` (quoted),
            // not `a.b` (unescaped). Without this, a top-level `"a.b" = "literal"`
            // field and a nested `a { b = "nested" }` path produce the same raw
            // dot-join `a.b`, causing a cache collision that makes `${a.b}` return
            // "literal" instead of "nested". (Review #124 Issue 1.)
            let full_cache_key =
                string_segments_to_key(self.resolving_field_path.iter().map(String::as_str));
            // xx.hocon#27 cluster 3h sr16: invalidate any cached entry for
            // this field's key BEFORE resolving it. The cache may hold a
            // stale "preview" value written when an earlier field (e.g.
            // `b = ${a}` declared before `a = ${?a}foo`) resolved a's concat
            // and cached the cycle-short-circuited result `"foo"`. Without
            // the invalidation, `a`'s own concat reads back `"foo"` from
            // cache and produces `"foofoo"`.
            self.cache.remove(&full_cache_key);
            let resolved_result = self.resolve_val(val, obj);
            self.resolving_field_path.pop();
            match resolved_result? {
                Some(resolved) => {
                    // Delayed merge: if both current and prior resolve to objects, deep merge
                    let final_value = if let HoconValue::Object(ref current_fields) = resolved {
                        if let Some(prior) = obj.prior_values.get(key) {
                            merged_with_prior = true;
                            let prior_result = self.resolve_saved(key, prior, obj);
                            if let Some(HoconValue::Object(prior_fields)) = prior_result? {
                                deep_merge_hocon_objects(prior_fields, current_fields.clone())
                            } else {
                                resolved
                            }
                        } else {
                            resolved
                        }
                    } else {
                        resolved
                    };
                    // xx.hocon#27 cluster 3h sr14+sr16: write the field's final
                    // resolved value to the substitution cache under its full
                    // dotted path. Without this, the self-ref code path's
                    // intermediate cache writes (prior values from is_self_ref
                    // branch at L290; cycle-handler results; external-caller
                    // preview values) survive as stale entries — external
                    // lookups like `b = ${a}` then read the prior instead of
                    // the post-concat final value (sr14: `b="x"` instead of
                    // `"xfoo"`; sr16: `a="foofoo"` because `a`'s own concat
                    // reads back `b`'s preview of `a`). The post-loop write
                    // here is always authoritative for fields the resolver
                    // commits into `result`.
                    self.charge_value_budget(&full_cache_key, &final_value)?;
                    self.cache
                        .insert(full_cache_key.clone(), final_value.clone());
                    // Resolving a nested object already cached its fields. Only
                    // a lookup since then, or a merge, can have changed them.
                    let still_cached = matches!(val, ResolverValue::Obj(_))
                        && self.cuts == 0
                        && !merged_with_prior
                        && self.lookups == lookups_before;
                    if !still_cached {
                        self.cache_descendants(&full_cache_key, &final_value)?;
                    }
                    result.insert(key.clone(), final_value);
                }
                None => {
                    // Unresolved optional: fall back to prior value
                    if let Some(prior) = obj.prior_values.get(key) {
                        let prior_result = self.resolve_saved(key, prior, obj);
                        if let Some(prior_resolved) = prior_result? {
                            self.charge_value_budget(&full_cache_key, &prior_resolved)?;
                            self.cache
                                .insert(full_cache_key.clone(), prior_resolved.clone());
                            self.cache_descendants(&full_cache_key, &prior_resolved)?;
                            result.insert(key.clone(), prior_resolved);
                        }
                    }
                }
            }
        }
        Ok(HoconValue::Object(result))
    }

    /// S13a.12: walk resolved-object fields by segment text. A missing
    /// segment or a walk into a scalar/array is path-absent → None.
    fn navigate_resolved_hocon_impl(v: &HoconValue, remainder: &[String]) -> Option<HoconValue> {
        let mut cur = v;
        for seg in remainder {
            match cur {
                HoconValue::Object(fields) => cur = fields.get(seg.as_str())?,
                _ => return None,
            }
        }
        Some(cur.clone())
    }

    /// rs.hocon#199: deduct the nodes of a value about to be cloned into the
    /// cache from the value budget (see VALUE_NODES_PER_SOURCE_NODE).
    fn charge_value_budget(&mut self, key: &str, value: &HoconValue) -> Result<(), ResolveError> {
        // Only after the guard has cut a cycle: a cut only happens where the
        // resolver would otherwise never have terminated, so no config that
        // loads (a large or deeply nested one included) is ever charged.
        if self.cuts == 0 {
            return Ok(());
        }
        self.charge_weight(key, value_nodes(value))
    }

    /// Deduct post-cut work (see [`POST_CUT_WORK`]); no-op before a cut.
    fn charge_work(&mut self, s: &SubstPlaceholder, units: usize) -> Result<(), ResolveError> {
        if self.cuts == 0 {
            return Ok(());
        }
        if units > self.post_cut_work {
            return Err(ResolveError {
                message: format!(
                    "substitution cycle too complex to resolve: {}",
                    segments_to_key(&s.segments)
                ),
                path: segments_to_key(&s.segments),
                line: s.line,
                col: s.col,
            });
        }
        self.post_cut_work -= units;
        Ok(())
    }

    fn charge_weight(&mut self, key: &str, n: usize) -> Result<(), ResolveError> {
        if self.cuts == 0 {
            return Ok(());
        }
        if n > self.value_budget {
            return Err(ResolveError {
                message: format!(
                    "resolved value too large: {key} keeps growing (a cycle through nested objects?)"
                ),
                path: key.to_string(),
                line: 0,
                col: 0,
            });
        }
        self.value_budget -= n;
        Ok(())
    }

    fn cache_descendants(&mut self, prefix: &str, value: &HoconValue) -> Result<(), ResolveError> {
        if let HoconValue::Object(fields) = value {
            for (key, child) in fields {
                // Use the same quoting rule as string_segments_to_key so that
                // a field key containing a dot (e.g. `"a.b"`) is stored as
                // `prefix."a.b"` (quoted), not `prefix.a.b` (ambiguous).
                let escaped_key = string_segments_to_key(std::iter::once(key.as_str()));
                let child_key = format!("{prefix}.{escaped_key}");
                // The cache key text is memory too (it grows with depth).
                self.charge_weight(&child_key, child_key.len() / 16)?;
                self.charge_value_budget(&child_key, child)?;
                self.cache.insert(child_key.clone(), child.clone());
                self.cache_descendants(&child_key, child)?;
            }
        }
        Ok(())
    }

    /// Whether the document has the first key of `s`'s path, so that `s` is not
    /// just an environment variable. An included file's path is tried with and
    /// without the prefix it was included under.
    fn names_a_document_key(&self, s: &SubstPlaceholder) -> bool {
        let first = s.prefix_len;
        s.segments.get(first).is_some_and(|key| {
            self.root.fields.contains_key(&key.text)
                || lookup_path(self.root, &s.segments[..=first]).is_some()
        })
    }

    fn resolve_val(
        &mut self,
        v: &ResolverValue,
        scope: &ResObj,
    ) -> Result<Option<HoconValue>, ResolveError> {
        match v {
            ResolverValue::Subst(s) => {
                let mut resolved = self.resolve_subst(s, scope)?;
                if let (None, Some(default)) = (&resolved, &s.default) {
                    if !self.names_a_document_key(s) {
                        resolved = self.resolve_val(default, scope)?;
                    }
                }
                // rs.hocon#203 review: after a cut, also charge every
                // substitution result as it is produced, so an array or string
                // that doubles on every lap of a cycle is stopped while it is
                // being built, not after its field is complete.
                if let (Some(v), true) = (&resolved, self.cuts > 0) {
                    self.charge_value_budget(&segments_to_key(&s.segments), v)?;
                }
                if self.in_saved_value {
                    let copied = resolved.as_ref().map_or(0, value_nodes);
                    self.count_saved_work(copied / SAVED_NODES_PER_UNIT)?;
                }
                Ok(resolved)
            }
            ResolverValue::Concat(c) => {
                if self.in_saved_value {
                    self.count_saved_work(c.nodes.len() / SAVED_NODES_PER_UNIT)?;
                }
                self.resolve_concat(&c.nodes, &c.separator_flags, c.line, c.col, scope)
            }
            ResolverValue::Obj(o) => self.resolve_res_obj(o).map(Some),
            ResolverValue::UnresolvedArray(items) => {
                // S13.12 (HOCON.md L635): an element that resolves to nothing
                // (an undefined optional substitution) is NOT added — Lightbend
                // yields [1, 3] for `[1, ${?missing}, 3]`, never [1, null, 3].
                // A literal `null` element resolves to a null scalar (Some),
                // and is kept.
                if self.in_saved_value {
                    self.count_saved_work(items.len())?;
                }
                let mut resolved_items = Vec::new();
                for item in items {
                    if let Some(resolved) = self.resolve_val(item, scope)? {
                        resolved_items.push(resolved);
                    }
                }
                Ok(Some(HoconValue::Array(resolved_items)))
            }
            ResolverValue::Resolved(hv) => {
                if self.in_saved_value {
                    self.count_saved_work(value_nodes(hv) / SAVED_NODES_PER_UNIT)?;
                }
                Ok(Some(hv.clone()))
            }
        }
    }

    /// Resolve the saved previous value of `parent`'s field `key`.
    fn resolve_saved(
        &mut self,
        key: &str,
        prior: &ResolverValue,
        parent: &ResObj,
    ) -> Result<Option<HoconValue>, ResolveError> {
        self.lookups += 1;
        let outer = std::mem::replace(&mut self.in_saved_value, true);
        self.resolving_field_path.push(key.to_string());
        let result = self.resolve_val(prior, parent);
        self.resolving_field_path.pop();
        self.in_saved_value = outer;
        result
    }

    /// Deduct from [`SAVED_WORK_CAP`]. Out of line: its callers recurse.
    #[inline(never)]
    fn count_saved_work(&mut self, units: usize) -> Result<(), ResolveError> {
        if self.saved_work_left < units {
            let path = string_segments_to_key(self.resolving_field_path.iter().map(String::as_str));
            return Err(ResolveError {
                message: format!(
                    "too many overridden values to resolve: objects nested under {path} are \
                     merged over each other too many times"
                ),
                path,
                line: 0,
                col: 0,
            });
        }
        self.saved_work_left -= units;
        Ok(())
    }

    fn current_field_is(&self, path: &[Segment]) -> bool {
        let current = &self.resolving_field_path;
        current.len() == path.len() && current.iter().zip(path).all(|(p, seg)| *p == seg.text)
    }

    /// Resolve `v` as the value of the field at `path`, whose parent object is
    /// `parent`, wherever the reference that leads there stands.
    ///
    /// The field path and the scope say which field a self-reference inside
    /// `v` belongs to. Left at the referring field, `${a.b}` inside `a.b` was
    /// not seen as a self-reference, and its previous value was looked up
    /// among the fields next to the referring one.
    fn resolve_at(
        &mut self,
        path: &[Segment],
        parent: &ResObj,
        v: &ResolverValue,
    ) -> Result<Option<HoconValue>, ResolveError> {
        if self.current_field_is(path) {
            // An earlier value of the current field: nothing new to wait for.
            return self.resolve_val(v, parent);
        }
        let here = path.iter().map(|seg| seg.text.clone()).collect();
        let referring = std::mem::replace(&mut self.resolving_field_path, here);
        self.waiting_field_paths.push(referring);
        let result = self.resolve_val(v, parent);
        self.resolving_field_path = self.waiting_field_paths.pop().unwrap_or_default();
        result
    }

    /// Post-cut work and nesting bounds around [`Self::resolve_subst_x`]
    /// (rs.hocon#203 review; no-ops before the first cut).
    fn resolve_subst(
        &mut self,
        s: &SubstPlaceholder,
        scope: &ResObj,
    ) -> Result<Option<HoconValue>, ResolveError> {
        if self.cuts > 0 && self.subst_depth >= POST_CUT_DEPTH {
            return Err(ResolveError {
                message: format!(
                    "substitution cycle too complex to resolve: {}",
                    segments_to_key(&s.segments)
                ),
                path: segments_to_key(&s.segments),
                line: s.line,
                col: s.col,
            });
        }
        self.charge_work(s, 1)?;
        self.lookups += 1;
        self.subst_depth += 1;
        let r = self.resolve_subst_x(s, scope);
        self.subst_depth -= 1;
        r
    }

    fn resolve_subst_x(
        &mut self,
        s: &SubstPlaceholder,
        scope: &ResObj,
    ) -> Result<Option<HoconValue>, ResolveError> {
        if s.known_absent {
            // S13a.12: a REQUIRED substitution folded to known_absent (prefix
            // fold with no below value at the navigated path) is the spec's
            // "undefined" classification — an error, not a silent
            // disappearance. The `+=` chain-bottom sentinel is always `${?…}`
            // and keeps the silent path.
            if !s.optional {
                let k = if s.list_suffix {
                    format!("{}[]", segments_to_key(&s.segments))
                } else {
                    segments_to_key(&s.segments)
                };
                if self.allow_unresolved {
                    use crate::value::PlaceholderValue;
                    return Ok(Some(HoconValue::Placeholder(PlaceholderValue {
                        path: k,
                        optional: false,
                    })));
                }
                return Err(ResolveError {
                    message: format!("could not resolve substitution: ${{{k}}}"),
                    path: k,
                    line: s.line,
                    col: s.col,
                });
            }
            return Ok(None);
        }

        // S13a.12 (HOCON.md L791): a substitution whose target lies INSIDE
        // the field currently being resolved (the field path is a proper
        // prefix of the target path, e.g. `foo : ${foo.a}` while resolving
        // `foo`) is self-referential and resolves against the field's
        // "below" value — its saved prior — never the final tree. Runs
        // before the cache fast path: the cache holds final-tree values.
        {
            // A waiting field counts too, with its saved prior read from its
            // own parent: `scope` belongs to the current field.
            let root: &'a ResObj = self.root;
            let encloses = |path: &Vec<String>| {
                !path.is_empty()
                    && path.len() < s.segments.len()
                    && path.iter().zip(&s.segments).all(|(p, seg)| *p == seg.text)
            };
            let enclosing = if encloses(&self.resolving_field_path) {
                Some((self.resolving_field_path.len(), Some(scope)))
            } else if self.current_field_is(&s.segments) {
                None
            } else {
                self.waiting_field_paths
                    .iter()
                    .rev()
                    .find(|path| encloses(path))
                    .map(|path| {
                        let n = path.len();
                        (n, lookup_placed(root, &s.segments[..n]).map(|(o, _)| o))
                    })
            };
            if let Some((n, parent)) = enclosing {
                let (field, inside) = s.segments.split_at(n);
                let rfp_key = segments_to_key(field);
                if !self.resolving_prefix_priors.contains(&rfp_key) {
                    let leaf = field[n - 1].text.as_str();
                    if let Some((parent, prior)) =
                        parent.and_then(|o| Some((o, o.prior_values.get(leaf)?)))
                    {
                        if self.cuts > 0 {
                            let units = source_nodes(prior);
                            if units > self.post_cut_work {
                                let key = segments_to_key(&s.segments);
                                return Err(ResolveError {
                                    message: format!(
                                        "substitution cycle too complex to resolve: {key}"
                                    ),
                                    path: key,
                                    line: s.line,
                                    col: s.col,
                                });
                            }
                            self.post_cut_work -= units;
                        }
                        let remainder: Vec<String> =
                            inside.iter().map(|seg| seg.text.clone()).collect();
                        self.resolving_prefix_priors.insert(rfp_key.clone());
                        let prior_result = self.resolve_at(field, parent, prior);
                        self.resolving_prefix_priors.remove(&rfp_key);
                        if let Some(prior_resolved) = prior_result? {
                            if let Some(nav) =
                                Self::navigate_resolved_hocon_impl(&prior_resolved, &remainder)
                            {
                                return Ok(Some(nav));
                            }
                        }
                    }
                }
                if s.optional {
                    return Ok(None);
                }
                let k = if s.list_suffix {
                    format!("{}[]", segments_to_key(&s.segments))
                } else {
                    segments_to_key(&s.segments)
                };
                if self.allow_unresolved {
                    use crate::value::PlaceholderValue;
                    return Ok(Some(HoconValue::Placeholder(PlaceholderValue {
                        path: k,
                        optional: false,
                    })));
                }
                return Err(ResolveError {
                    message: format!("could not resolve substitution: ${{{k}}}"),
                    path: k,
                    line: s.line,
                    col: s.col,
                });
            }
        }

        // Cache key includes list_suffix to prevent `${X}` and `${X[]}` collisions:
        // both resolve via different code paths (scalar fallback vs resolve_env_list)
        // and can produce different values, so they must occupy distinct cache slots.
        // Convergent with ts.hocon fix (same bug pattern). go.hocon is unaffected
        // because its cache is only used for self-ref recovery, not general memo.
        // Pin: tests/env_var_list_test.rs cache-disambiguation regression.
        let key = if s.list_suffix {
            format!("{}[]", segments_to_key(&s.segments))
        } else {
            segments_to_key(&s.segments)
        };

        if let Some(cached) = self.cache.get(&key) {
            return Ok(Some(cached.clone()));
        }

        if self.resolving.contains(&key) {
            // Cycle detected: look back to the values this key had before, newest
            // first. The first one that is defined is the answer.
            let root: &'a ResObj = self.root;
            let mut resolved_to_nothing = false;
            for (parent, prior) in previous_values(root, &s.segments) {
                self.charge_work(s, 2 * source_nodes(prior))?;
                // xx.hocon#27 cluster 3h sr12: if the prior itself contains a
                // self-ref to the same key (e.g. `foo.a = ${?foo.a}bar; foo.b
                // = ${foo.a}` saves Obj({a:Concat[${?foo.a},bar]}) as foo's
                // prior), resolving it would re-discover the same self-ref
                // and recurse infinitely. Treat as no-prior.
                if super::fold_self_ref::contains_subst_by_path(prior, &s.segments) {
                    continue;
                }
                let state = PriorReentry {
                    resolving: sorted(&self.resolving),
                    prefix_priors: sorted(&self.resolving_prefix_priors),
                    field_path: self
                        .resolving_field_path
                        .iter()
                        .take(self.max_subst_len)
                        .cloned()
                        .collect(),
                };
                // After a cut, building and comparing snapshots is work too:
                // with long keys it dominated (rs.hocon#203 review: 120 keys
                // of 2,000 chars took 20 s). Charge it to the work budget.
                if self.cuts > 0 {
                    let bytes: usize = state
                        .resolving
                        .iter()
                        .chain(&state.prefix_priors)
                        .chain(&state.field_path)
                        .map(|k| k.len() + 1)
                        .sum();
                    let depth = self.prior_reentry.get(&key).map_or(0, Vec::len);
                    self.charge_work(s, (depth + 1).saturating_mul(1 + bytes / 16))?;
                }
                if self
                    .prior_reentry
                    .get(&key)
                    .is_some_and(|outer| outer.contains(&state))
                {
                    // Re-entering would repeat an enclosing resolution
                    // (rs.hocon#199): the cycle cannot be broken.
                    self.cuts += 1;
                    resolved_to_nothing = false;
                    break;
                }
                self.prior_reentry
                    .entry(key.clone())
                    .or_default()
                    .push(state);
                // Surgical: only remove the current cycling key from the
                // swapped-in set; other in-flight resolutions stay guarded.
                let mut fresh_resolving = self.resolving.clone();
                fresh_resolving.remove(&key);
                std::mem::swap(&mut self.resolving, &mut fresh_resolving);
                let result = self.resolve_at(&s.segments, parent, prior);
                std::mem::swap(&mut self.resolving, &mut fresh_resolving);
                if let Some(outer) = self.prior_reentry.get_mut(&key) {
                    outer.pop();
                    if outer.is_empty() {
                        self.prior_reentry.remove(&key);
                    }
                }
                if let Some(value) = result? {
                    return Ok(Some(value));
                }
                resolved_to_nothing = true;
            }
            // Every previous value was an undefined `${?x}`.
            if resolved_to_nothing {
                return Ok(None);
            }
            if s.optional {
                return Ok(None);
            }
            return Err(ResolveError {
                message: format!("circular substitution: {}", key),
                path: key,
                line: s.line,
                col: s.col,
            });
        }

        self.resolving.insert(key.clone());

        let result = self.resolve_subst_inner(s, scope, &key);

        self.resolving.remove(&key);
        result
    }

    fn resolve_subst_inner(
        &mut self,
        s: &SubstPlaceholder,
        scope: &ResObj,
        key: &str,
    ) -> Result<Option<HoconValue>, ResolveError> {
        let root: &'a ResObj = self.root;
        let found = lookup_placed(root, &s.segments);
        if let (Some((_, f)), true) = (found, self.cuts > 0) {
            self.charge_work(s, source_nodes(f))?;
        }

        if let Some((parent, found)) = found {
            // Self-referential substitution: only use prior value when the substitution
            // path matches the key we found (e.g., b=${b} where fields[b]=Subst(b)).
            //
            // #120 cross-impl with go.hocon's containsSubstByIdentity (PR #123):
            // the outer wrapping type guard widens from Subst/Concat-only to all
            // ResolverValue variants so substitutions embedded as array elements
            // (`a = [${a}, "x"]`) or object field values
            // (`o = { history = ${o}, ... }`) are also detected as self-references.
            // Pre-#120 these patterns silently produced wrong values (object) or
            // crashed (array element) because the outer `matches!` excluded them
            // from the self-ref short-circuit.
            {
                // Guard: the self-ref short-circuit only fires when the field currently
                // being assigned IS the field that the substitution points at.
                // Without this guard, resolving `b = ${a}` would see that `a`'s value
                // is `${?a}foo` (a self-referential concat) and mis-fire the short-circuit,
                // returning an error instead of resolving `a` normally and giving `b = "foo"`.
                //
                // `resolving_field_path` holds the leaf keys pushed by `resolve_res_obj`
                // as it recurses into nested objects, giving the full path of the field
                // being assigned (e.g. `["foo", "a"]` while resolving `foo.a = …`).
                // We compare by text so quoting differences don't cause false negatives.
                // is_owner: the substitution path is an ANCESTOR of (or equal to)
                // the field currently being assigned. Pre-#120 this was a strict
                // length-equality check, which excluded the case where
                // resolving_field_path is deeper than s.segments — e.g. inside
                // `o = { history = ${o} }`, resolving "o.history" with rfp=["o","history"]
                // but s.segments=["o"]. The strict check returned false, so the
                // outer resolve_subst fell through to resolve_val on the looked-up
                // value (which then re-resolved the inner ${o} via the cycle path,
                // producing a wrong outer wrapping). Prefix-match widens this to:
                // s.segments matches rfp[0..s.segments.len()], i.e. s points at
                // an ancestor of the current field. Preserves the original
                // false-positive guard from Phase 6 #3f because path-equality on
                // the prefix is still required.
                // The field being assigned is the current one or one waiting
                // for it.
                let owns = |path: &Vec<String>| {
                    path.len() >= s.segments.len()
                        && path.iter().zip(&s.segments).all(|(p, seg)| *p == seg.text)
                };
                let is_owner =
                    owns(&self.resolving_field_path) || self.waiting_field_paths.iter().any(owns);
                let is_self_ref =
                    is_owner && super::fold_self_ref::contains_subst_by_path(found, &s.segments);
                let owns_from_below = owns(&self.resolving_field_path)
                    && self.resolving_field_path.len() > s.segments.len();
                if is_self_ref {
                    // xx.hocon#27 round-3 review #124 (Codex P2): for multi-segment
                    // self-refs (`${?o.a}` while resolving `o.a`), prefer the LEAF
                    // prior in the current scope (`scope.prior_values[a] = "x"`)
                    // over navigating into the outer prior root (`root.prior[o].a`
                    // which may be the post-fold form `"xbar"` when a partial
                    // overwrite saved a folded snapshot at the parent level).
                    //
                    // The leaf prior is the spec-correct "previous value of this
                    // specific field" — the outer-prior navigation can yield a
                    // post-fold value when an Obj-Obj overwrite folded existing
                    // nested self-refs to seed `${?o}` (whole-object) references
                    // in the new value. For `${?o.a}` self-ref, the unfolded leaf
                    // prior is what spec says to consult.
                    //
                    // sr21 repro: `o.a="x"; o.b=0; o.a=${?o.a}bar; o={b=1}` — the
                    // strict-subset overwrite folds outer prior to `{a:"xbar",b:0}`,
                    // but the live `${?o.a}` Concat must read inner leaf prior
                    // `a="x"` to produce `"xbar"`, not the folded `"xbar"` which
                    // double-folds to `"xbarbar"`.
                    //
                    // From below the target (`o.a { a = 1, a = 2, h = ${?o.a} }`)
                    // there is no leaf prior to use: `scope` is the target
                    // itself, and its `a` is a different field.
                    if s.segments.len() > 1 && !owns_from_below {
                        let leaf_seg = s.segments.last().map(|seg| seg.text.as_str()).unwrap_or("");
                        let parent = if self.current_field_is(&s.segments) {
                            scope
                        } else {
                            parent
                        };
                        if let Some(leaf_prior) = parent.prior_values.get(leaf_seg) {
                            // sr12 guard: if the leaf prior itself contains a
                            // self-ref to the same key, treat as no-prior to
                            // avoid infinite recursion.
                            if !super::fold_self_ref::contains_subst_by_path(
                                leaf_prior,
                                &s.segments,
                            ) {
                                let result = self.resolve_at(&s.segments, parent, leaf_prior)?;
                                if let Some(ref r) = result {
                                    self.cache.insert(key.to_string(), r.clone());
                                }
                                return Ok(result);
                            }
                        }
                    }
                    let root_seg = s.segments.first().map(|s| s.text.as_str()).unwrap_or("");
                    // `root_seg` names a field of the root, never of `scope`.
                    let prior_root = root.prior_values.get(root_seg).map(|p| &**p);
                    if let Some(prior_root) = prior_root {
                        // For multi-segment paths (e.g. foo.a), navigate into the prior
                        // root object to find the value at the full path.
                        let prior = if s.segments.len() > 1 {
                            if let ResolverValue::Obj(prior_obj) = prior_root {
                                lookup_path(prior_obj, &s.segments[1..])
                            } else {
                                None
                            }
                        } else {
                            Some(prior_root)
                        };
                        if let Some(prior) = prior {
                            // xx.hocon#27 cluster 3h sr12: when the saved prior
                            // itself contains a self-ref to the same key (e.g.
                            // `foo.a = ${?foo.a}bar; foo.b = ${foo.a}` saves the
                            // unfolded Concat[${?foo.a},bar] as foo's prior),
                            // resolving the prior would re-discover the same
                            // self-ref and recurse infinitely. Treat as no-prior
                            // and fall through to the optional/required
                            // short-circuit below — semantically there is no
                            // "previous resolved value" to look back to.
                            if !super::fold_self_ref::contains_subst_by_path(prior, &s.segments) {
                                let result = self.resolve_at(&s.segments, parent, prior)?;
                                if let Some(ref r) = result {
                                    self.cache.insert(key.to_string(), r.clone());
                                }
                                return Ok(result);
                            }
                        }
                        // Prior root exists but nested path not found OR prior
                        // contains the same self-ref — fall through.
                    }
                    // Spec L841: no prior + self-ref → optional yields undefined; required errors.
                    if s.optional {
                        // Return None (undefined) — the concat-layer optional-omission rule
                        // (Phase 6 #3b) will omit this from the fold input.
                        // Note: no explicit cache entry is inserted here; undefined is
                        // encoded by absence from the cache (cache stores HoconValue, not
                        // Option<HoconValue>). Re-resolving the same self-ref deterministically
                        // returns None without a cached entry — spec Q2 idempotency is
                        // satisfied structurally.
                        return Ok(None);
                    }
                    return Err(ResolveError {
                        message: format!(
                            "could not resolve substitution: ${{{key}}} (self-referential with no prior value)"
                        ),
                        path: key.to_string(),
                        line: s.line,
                        col: s.col,
                    });
                }
            }
            let mut result = self.resolve_at(&s.segments, parent, found)?;

            // Delayed merge: if the resolved value is an Object and there is a prior
            // value for the root segment, resolve the prior and deep merge underneath.
            // Only apply for single-segment paths; for multi-segment paths (e.g. foo.bar),
            // the prior value of the root segment (foo) is a different object and must not
            // be merged into the resolved value of the full path.
            if s.segments.len() == 1 {
                if let Some(HoconValue::Object(ref current_fields)) = result {
                    let root_seg = s.segments.first().map(|s| s.text.as_str()).unwrap_or("");
                    let prior = self.root.prior_values.get(root_seg).cloned();
                    if let Some(prior) = prior {
                        if let Some(HoconValue::Object(prior_fields)) =
                            self.resolve_at(&s.segments, root, &prior)?
                        {
                            let merged =
                                deep_merge_hocon_objects(prior_fields, current_fields.clone());
                            // Resolving the prior cached its fields under this
                            // key's own path: put the current ones back.
                            self.cache_descendants(key, &merged)?;
                            result = Some(merged);
                        }
                    }
                }
            }

            if let Some(ref r) = result {
                self.cache.insert(key.to_string(), r.clone());
            }
            return Ok(result);
        }

        // S14c.2 (rs.hocon#44): config-path fallback for relativized substitutions.
        //
        // When a substitution inside an included file references an ancestor-scope
        // variable that doesn't exist at the relativized path, try the ORIGINAL
        // (non-relativized) path against the merged root. This matches Lightbend's
        // "resolve against the fully merged tree" behaviour — included files see
        // ancestor variables that don't exist at the include's prefix scope.
        //
        // Tried only after the relativized lookup misses, so the relativized path
        // still wins when both exist. Tried BEFORE env-var fallback so config
        // values take precedence over env vars (matching the primary-lookup
        // ordering).
        //
        // Delayed-merge mirror: when the fallback resolves to an `Object` AND the
        // original path is single-segment AND the root has a prior value for that
        // segment, deep-merge prior + current — same rule the primary lookup
        // applies (see lines 295-313 above). Without this, a config like
        // `y = { a = 1 }; y = ${z}; z = { b = 2 }; bar { include "..." }` where
        // the included file does `ref = ${y}` would yield `bar.ref = { b = 2 }`
        // via the fallback while `y` at root would yield `{ a = 1, b = 2 }` —
        // a silent divergence. See Codex review on PR #117 for the reproducer.
        if s.prefix_len > 0 && s.segments.len() > s.prefix_len {
            let original_segments = &s.segments[s.prefix_len..];
            if let Some((parent, fallback_found)) = lookup_placed(root, original_segments) {
                let mut result = self.resolve_at(original_segments, parent, fallback_found)?;

                if original_segments.len() == 1 {
                    if let Some(HoconValue::Object(ref current_fields)) = result {
                        let root_seg = original_segments
                            .first()
                            .map(|s| s.text.as_str())
                            .unwrap_or("");
                        let prior = self.root.prior_values.get(root_seg).cloned();
                        if let Some(prior) = prior {
                            if let Some(HoconValue::Object(prior_fields)) =
                                self.resolve_at(original_segments, root, &prior)?
                            {
                                let merged =
                                    deep_merge_hocon_objects(prior_fields, current_fields.clone());
                                // As above, under the original path.
                                let original_key = segments_to_key(original_segments);
                                self.cache_descendants(&original_key, &merged)?;
                                result = Some(merged);
                            }
                        }
                    }
                }

                if let Some(ref r) = result {
                    self.cache.insert(key.to_string(), r.clone());
                }
                return Ok(result);
            }
        }

        // S13c: env-var list expansion — `${X[]}` / `${?X[]}`.
        // When list_suffix=true and config lookup missed, delegate entirely to
        // resolve_env_list. The scalar env fallback below is SUPPRESSED (S13c.5).
        if s.list_suffix && self.use_system_environment {
            let result = self.resolve_env_list(s, key)?;
            if let Some(ref r) = result {
                self.cache.insert(key.to_string(), r.clone());
            }
            return Ok(result);
        }

        // Env var fallback — use raw dot-join (no quoting) to match Lightbend behavior.
        // Gated by use_system_environment (E12 T1).
        if self.use_system_environment {
            let env_key = s
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(".");
            let env_result = self.env.get(&env_key).cloned().or_else(|| {
                if s.prefix_len > 0 && s.segments.len() > s.prefix_len {
                    let original_key = s.segments[s.prefix_len..]
                        .iter()
                        .map(|s| s.text.as_str())
                        .collect::<Vec<_>>()
                        .join(".");
                    self.env.get(&original_key).cloned()
                } else {
                    None
                }
            });
            if let Some(env_val) = env_result {
                let result = HoconValue::Scalar(ScalarValue::string(env_val));
                self.cache.insert(key.to_string(), result.clone());
                return Ok(Some(result));
            }
        }

        if s.optional {
            return Ok(None);
        }

        // allow_unresolved: keep unresolved mandatory substitutions as Placeholder values
        // (E12 T1). This preserves is_resolved()=false on the result and allows
        // get_*() to return Err("not resolved") rather than Err("key not found").
        if self.allow_unresolved {
            use crate::value::PlaceholderValue;
            return Ok(Some(HoconValue::Placeholder(PlaceholderValue {
                path: key.to_string(),
                optional: false,
            })));
        }

        Err(ResolveError {
            message: format!("could not resolve substitution: ${{{}}}", key),
            path: key.to_string(),
            line: s.line,
            col: s.col,
        })
    }

    /// Resolve env-var-list expansion for `${X[]}` / `${?X[]}` (S13c).
    ///
    /// Candidates are tried in order: fully-qualified base first, then bare
    /// (prefix-stripped) base (matching the scalar env fallback order).
    /// First candidate whose `<base>_0` key is present in the env wins entirely —
    /// no cross-base merging. Empty-string values are preserved (ev10).
    ///
    /// Returns:
    /// - `Ok(Some(HoconValue::Array(...)))` — one or more elements found.
    /// - `Ok(None)` — no elements found AND `s.optional`.
    /// - `Err(ResolveError)` — no elements found AND `!s.optional`.
    fn resolve_env_list(
        &self,
        s: &SubstPlaceholder,
        key: &str,
    ) -> Result<Option<HoconValue>, ResolveError> {
        // Build candidate base names (same order as scalar env fallback).
        let full_base = s
            .segments
            .iter()
            .map(|seg| seg.text.as_str())
            .collect::<Vec<_>>()
            .join(".");
        let mut candidates: Vec<String> = vec![full_base];
        if s.prefix_len > 0 && s.segments.len() > s.prefix_len {
            let bare_base = s.segments[s.prefix_len..]
                .iter()
                .map(|seg| seg.text.as_str())
                .collect::<Vec<_>>()
                .join(".");
            candidates.push(bare_base);
        }

        for base in &candidates {
            let probe = format!("{}_0", base);
            if self.env.contains_key(&probe) {
                // This base has _0 — scan _0, _1, … until first absent key.
                let mut elements: Vec<HoconValue> = Vec::new();
                let mut i: usize = 0;
                loop {
                    let k = format!("{}_{}", base, i);
                    match self.env.get(&k) {
                        Some(v) => {
                            elements.push(HoconValue::Scalar(ScalarValue::string(v.clone())));
                            i += 1;
                        }
                        None => break,
                    }
                }
                return Ok(Some(HoconValue::Array(elements)));
            }
        }

        // No candidate base had _0.
        if s.optional {
            return Ok(None);
        }
        Err(ResolveError {
            message: format!(
                "could not resolve substitution: ${{{key}}} (no environment variable {}_0 found)",
                candidates[0]
            ),
            path: key.to_string(),
            line: s.line,
            col: s.col,
        })
    }

    fn resolve_concat(
        &mut self,
        nodes: &[ResolverValue],
        separator_flags: &[bool],
        line: usize,
        col: usize,
        scope: &ResObj,
    ) -> Result<Option<HoconValue>, ResolveError> {
        let mut resolved: Vec<(HoconValue, bool)> = Vec::new();
        for (i, n) in nodes.iter().enumerate() {
            let is_sep = separator_flags.get(i).copied().unwrap_or(false);
            if let Some(v) = self.resolve_val(n, scope)? {
                resolved.push((v, is_sep));
            }
        }

        // All operands collapsed (all optional substitutions undefined):
        // Per HOCON spec § "Optional substitution materialisation in concat contexts",
        // when every operand in a concat resolves to undefined, the entire field
        // is omitted (same rule as a standalone undefined optional substitution).
        // E.g. `a = ${?x}${?y}` with both undefined → `{}` (no `a` key).
        if resolved.is_empty() {
            return Ok(None);
        }
        if resolved.len() == 1 {
            return Ok(Some(resolved.into_iter().next().unwrap().0));
        }

        // Pairwise left-to-right fold (NORMATIVE per spec §"Multi-piece concat is
        // left-to-right pairwise").
        //
        // Why a fold instead of a single-pass classify-then-dispatch loop:
        //   A single-pass loop that checks "any array present → array branch" converts
        //   each Object element independently. When adjacent Objects have overlapping
        //   numeric keys, independent conversion preserves both values (wrong). The
        //   spec requires Object+Object to merge first (so the later key wins), then
        //   convert when a list partner is reached. A pairwise fold matches Lightbend's
        //   ConfigConcatenation.consolidate semantics exactly.
        //
        // Separator handling:
        //   Separators (parser-synthesized whitespace tokens) are kept in the sequence
        //   but join_pair treats them as pass-through scalars for non-object/array
        //   concat. For object and array concat, separators are skipped (is_sep=true).
        //   This preserves the original behaviour where whitespace contributes to
        //   string concatenation (e.g. "foo bar") but is discarded for structured types.
        //
        // join_pair type-pair cases (separators are folded as scalars):
        //   Object + Object → deep-merge, skip is_sep between them (S10.3)
        //   Array  + Object → numeric_object_to_array; if Some → concat; if None → Err (S10.4)
        //   Object + Array  → symmetric (S10.4)
        //   Array  + Array  → array concat
        //   Array  + Scalar → Err (S10.13)
        //   Scalar + Array  → Err (S10.13)
        //   Scalar + Object → Err (S10.13)
        //   Object + Scalar → Err (S10.13)
        //   Scalar + Scalar → string concat (separator whitespace contributes its raw value)

        // Determine whether we are in an object/array concat (where separators are
        // skipped) or a scalar concat (where separators contribute their text).
        let has_structured = resolved
            .iter()
            .any(|(v, _)| matches!(v, HoconValue::Object(_) | HoconValue::Array(_)));

        if has_structured {
            // Object/array concat: filter separators first, then pairwise fold.
            let non_sep: Vec<HoconValue> = resolved
                .into_iter()
                .filter(|(_, is_sep)| !is_sep)
                .map(|(v, _)| v)
                .collect();

            if non_sep.is_empty() {
                // All operands were separators (unusual): treat as omitted.
                return Ok(None);
            }
            if non_sep.len() == 1 {
                return Ok(Some(non_sep.into_iter().next().unwrap()));
            }

            // Allow-unresolved: if any operand is still a Placeholder, the
            // structured concat cannot be folded yet — defer instead of hitting
            // the S10.13 Scalar/Array type check in join_pair. This covers a
            // desugared `x += 1` (≡ `x = ${?x} [1]`) whose prior `x` is an
            // unresolved substitution (`x = ${missing}\nx += 1` under
            // allow_unresolved). Mirrors the scalar-branch deferral below.
            if non_sep
                .iter()
                .any(|v| matches!(v, HoconValue::Placeholder(_)))
            {
                use crate::value::PlaceholderValue;
                return Ok(Some(HoconValue::Placeholder(PlaceholderValue {
                    path: "<unresolved-concat>".into(),
                    optional: false,
                })));
            }

            let mut iter = non_sep.into_iter();
            let first = iter.next().unwrap();
            return iter
                .try_fold(first, |l, r| join_pair(l, r, line, col))
                .map(|v| Ok(Some(v)))?;
        }

        // Scalar-only concat: include separators so whitespace contributes to the result
        // (e.g., "foo bar" where the space token is a separator).
        //
        // Allow-unresolved: if any operand is a Placeholder, the entire concat result
        // is unresolved.  We cannot produce a concrete string because we don't know
        // the actual values yet.  Return a combined Placeholder so that
        // `is_resolved()` stays false and callers get a proper NotResolved error.
        // (dr14: `a = ${x} ${y}` with allow_unresolved=true — both undefined.)
        let has_placeholder = resolved
            .iter()
            .any(|(v, _)| matches!(v, HoconValue::Placeholder(_)));
        if has_placeholder {
            use crate::value::PlaceholderValue;
            // T2 fix: use a sentinel path instead of joining operand paths with `+`.
            // The old `join("+")` approach produced a fake substitution key (e.g.
            // "x+y") that hocon_map_to_res_obj would later try to round-trip back
            // to a SubstPlaceholder, silently corrupting re-resolution.
            //
            // The sentinel "<unresolved-concat>" is detected by hocon_value_to_resolver
            // (in resolver/mod.rs) and passed through as-is rather than reconstructed
            // as a Subst. Re-resolution uses the unresolved_tree preserved by T1 (which
            // retains the real ConcatPlaceholder structure), not this HoconValue marker.
            return Ok(Some(HoconValue::Placeholder(PlaceholderValue {
                path: "<unresolved-concat>".into(),
                optional: false,
            })));
        }
        let s: String = resolved.iter().map(|(v, _)| stringify_value(v)).collect();
        Ok(Some(HoconValue::Scalar(ScalarValue::string(s))))
    }
}

/// Pairwise join for the left-to-right concat fold.
///
/// Implements the `join_pair(left, right)` spec pseudocode per S10/S15.
/// Allowed pairs: Object+Object (deep-merge), Array+Object (S15 numeric bridge,
/// else Err S10.4), Object+Array (symmetric), Array+Array (concat),
/// Scalar+Scalar (string-concat). All other pairs return `Err(ResolveError)`.
///
/// Produces `Err(ResolveError)` for every spec-disallowed type pair
/// (S10.4 array/object mix, S10.13 scalar/structured mix, S10.19 subst-resolved).
fn join_pair(
    left: HoconValue,
    right: HoconValue,
    line: usize,
    col: usize,
) -> Result<HoconValue, ResolveError> {
    match (left, right) {
        // Object + Object → deep-merge (S10.3)
        (HoconValue::Object(lf), HoconValue::Object(rf)) => Ok(deep_merge_hocon_objects(lf, rf)),

        // Array + Object → S15.3: try numeric-keyed object conversion; error if None (S10.4)
        (HoconValue::Array(mut arr), obj @ HoconValue::Object(_)) => {
            match numeric_object_to_array(&obj) {
                Some(converted) => {
                    arr.extend(converted);
                    Ok(HoconValue::Array(arr))
                }
                None => Err(ResolveError::concat_type_mismatch(
                    "array", "object", line, col,
                )),
            }
        }

        // Object + Array → S15.3 symmetric; error if None (S10.4)
        (obj @ HoconValue::Object(_), HoconValue::Array(right_arr)) => {
            match numeric_object_to_array(&obj) {
                Some(mut converted) => {
                    converted.extend(right_arr);
                    Ok(HoconValue::Array(converted))
                }
                None => Err(ResolveError::concat_type_mismatch(
                    "object", "array", line, col,
                )),
            }
        }

        // Array + Array → array concat
        (HoconValue::Array(mut left_arr), HoconValue::Array(right_arr)) => {
            left_arr.extend(right_arr);
            Ok(HoconValue::Array(left_arr))
        }

        // Array + Scalar → error per S10.13 (spec L373: arrays invalid in string concat)
        (HoconValue::Array(_), scalar) => Err(ResolveError::concat_type_mismatch(
            "array",
            type_name(&scalar),
            line,
            col,
        )),

        // Scalar + Array → error per S10.13
        (scalar, HoconValue::Array(_)) => Err(ResolveError::concat_type_mismatch(
            type_name(&scalar),
            "array",
            line,
            col,
        )),

        // Scalar pairs: reject if either side is an Object (S10.13); string-concat otherwise
        (left, right) => {
            if matches!(left, HoconValue::Object(_)) || matches!(right, HoconValue::Object(_)) {
                return Err(ResolveError::concat_type_mismatch(
                    type_name(&left),
                    type_name(&right),
                    line,
                    col,
                ));
            }
            let s = format!("{}{}", stringify_value(&left), stringify_value(&right));
            Ok(HoconValue::Scalar(ScalarValue::string(s)))
        }
    }
}

/// Return the type-name string for a HoconValue, used in error messages.
///
/// For scalars, returns the specific subtype name ("null", "boolean", "number",
/// "string") per spec §"Required content in the error message".
fn type_name(v: &HoconValue) -> &'static str {
    match v {
        HoconValue::Object(_) => "object",
        HoconValue::Array(_) => "array",
        HoconValue::Placeholder(_) => "placeholder",
        HoconValue::Scalar(sv) => match sv.value_type {
            crate::value::ScalarType::Null => "null",
            crate::value::ScalarType::Boolean => "boolean",
            crate::value::ScalarType::Number => "number",
            crate::value::ScalarType::String => "string",
        },
    }
}

fn stringify_value(v: &HoconValue) -> String {
    match v {
        HoconValue::Scalar(sv) => sv.raw.clone(),
        HoconValue::Array(_) => {
            unreachable!(
                "stringify_value invariant: type-check rejects Array in string-concat per S10.13"
            )
        }
        HoconValue::Object(_) => {
            unreachable!(
                "stringify_value invariant: type-check rejects Object in string-concat per S10.13"
            )
        }
        HoconValue::Placeholder(pv) => {
            // Should not be called on unresolved placeholders in string concat;
            // treat as empty string to avoid panic in allow_unresolved mode.
            format!("${{{}}}", pv.path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::ScalarValue;

    /// Fix #2: type_name must return scalar subtype names (not "scalar").
    #[test]
    fn type_name_null_scalar() {
        let v = HoconValue::Scalar(ScalarValue::null());
        assert_eq!(type_name(&v), "null");
    }

    #[test]
    fn type_name_boolean_scalar() {
        let v = HoconValue::Scalar(ScalarValue::boolean(true));
        assert_eq!(type_name(&v), "boolean");
    }

    #[test]
    fn type_name_number_scalar() {
        let v = HoconValue::Scalar(ScalarValue::number("42".to_string()));
        assert_eq!(type_name(&v), "number");
    }

    #[test]
    fn type_name_string_scalar() {
        let v = HoconValue::Scalar(ScalarValue::string("hello".to_string()));
        assert_eq!(type_name(&v), "string");
    }

    #[test]
    fn concat_error_message_contains_null_not_scalar() {
        // a = null [1] → null + array → error message must say "null", not "scalar"
        let err = join_pair(
            HoconValue::Scalar(ScalarValue::null()),
            HoconValue::Array(vec![]),
            0,
            0,
        )
        .unwrap_err();
        assert!(
            err.message.contains("null"),
            "expected 'null' in error message, got: {}",
            err.message
        );
        assert!(
            !err.message.contains("scalar"),
            "error message must not say 'scalar', got: {}",
            err.message
        );
    }

    /// Fix #3: concat type-mismatch errors must include non-zero line/col.
    #[test]
    fn concat_type_mismatch_error_has_position() {
        // Line 2, col 5 is where the concat value starts: "a = [1] {b:1}"
        // The value [1] {b:1} is a concat whose offending pair is array+object.
        let input = "\na = [1] {b: 1}\n";
        let env = std::collections::HashMap::new();
        let err = crate::parse_with_env(input, &env).unwrap_err();
        if let crate::HoconError::Resolve(re) = err {
            assert!(
                re.line != 0,
                "concat type-mismatch error must have non-zero line, got line={}",
                re.line
            );
            assert!(
                re.col != 0,
                "concat type-mismatch error must have non-zero col, got col={}",
                re.col
            );
        } else {
            panic!("expected ResolveError, got: {:?}", err);
        }
    }

    /// Fix #3: scalar+object concat error must also carry position.
    #[test]
    fn concat_scalar_plus_object_error_has_position() {
        let input = "a = x {b: 1}\n";
        let env = std::collections::HashMap::new();
        let err = crate::parse_with_env(input, &env).unwrap_err();
        if let crate::HoconError::Resolve(re) = err {
            assert!(re.line != 0, "line must be non-zero, got {}", re.line);
            assert!(re.col != 0, "col must be non-zero, got {}", re.col);
        } else {
            panic!("expected ResolveError, got: {:?}", err);
        }
    }
}
