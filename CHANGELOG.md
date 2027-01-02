# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- **BREAKING: a config whose substitutions build a very large value is now an
  error** ([xx.hocon#156](https://github.com/o3co/xx.hocon/issues/156)).
  References that copy a value many times (`b = [${a}, ${a}]`, `c = [${b},
  ${b}]`, …) could turn a few lines into gigabytes. Substitutions may now add
  at most 5,000,000 units to what the document itself holds: each value is one
  unit, and a string or a key adds one unit per 16 bytes. Past that, resolving
  fails with a `ResolveError` ("resolved value too large") whose `kind` is
  `ResolveErrorKind::ResolutionLimit`. An ordinary config stays far below the
  limit, and what the document and its includes write out themselves does not
  count. If a config is affected, write the repeated value out, or load its
  parts as separate configs.

### Fixed

- **BREAKING: the limit of 128 nesting levels holds for a document and its
  includes together** ([#251](https://github.com/o3co/rs.hocon/issues/251)).
  Each included file started again at zero, so a few deep files, one included
  inside the other, could exhaust the stack and abort the process. An included
  file (also a `.properties` file or a package) now counts on from the place it
  is included at. Past the limit, loading fails with a `ResolveError` that names
  the included file. If a config is affected, include the deep file nearer the
  root and refer to it with a substitution.
- **BREAKING: the `yaml` adapter refuses a document nested deeper than 128
  levels** ([#251](https://github.com/o3co/rs.hocon/issues/251)), with an
  `AdapterError`. It had no limit, and deep text aborted the process. An alias
  counts as deep as the node it stands for. `from_value` holds a tree you
  decoded yourself to the same limit. Flatten such a document before loading it.
- **`get_config` on a config that is not resolved returned one that said it
  was** ([#256](https://github.com/o3co/rs.hocon/issues/256)). With
  `s { a = ${missing} }` parsed without resolving, `get_config("s")` gave a
  config whose `is_resolved()` was `true` and whose `resolve` returned `Ok`
  without resolving anything. `is_resolved()` is now `false`, `resolve` looks
  the substitutions up (here an error), and passing such a config as the
  source of `resolve_with` is the `NotResolved` error it is for any other
  unresolved source. A sub-object without substitutions is unchanged.

## [1.15.0] - 2027-01-01

**Minor, with breaking changes.** rs.hocon now reads substitutions,
self-references and merges as Lightbend 1.4.10 does, through a new resolution
layer that the four o3co implementations (go, rs, ts and py) share. Most
configs read the same; some that loaded before are now an error, and a few give
another value. Start with "Upgrading from 1.14", just below. "Before" means
1.14.6, the last 1.14 release.

Parsing takes longer than in 1.14: up to about 1.5 times as long in our
benchmarks, old and new on the same machine.

### Upgrading from 1.14

**Values that change without an error.** Look for these first, or load your
configs with both versions and compare the results.

| In a config | 1.14 | 1.15.0 | To keep the old value |
| --- | --- | --- | --- |
| `a = -.5` | the number -0.5 | the text `"-.5"` | `a = -0.5` |
| `c = ${d}`, then `c.x += 1` and `c.x += 2` on two lines (with `d { x = [] }`) | `[1, 2]` | `[2]`: the first append is lost | `c { x += 1, x += 2 }` |
| `a = [init]`, `a = [${?a}, x]` | `[[init], x]` | `[x]` | `a0 = [init]`, `a = [${a0}, x]`; to extend the list, `a = ${?a} [x]` |
| `c { x = 1 }`, `c.all = ${?c}` | `c.all` is `{ x = 1 }` | `c.all` is left out | Copy from a key outside `c` |
| `a = { x = 1 }`, `a = ${?UNSET}`, `a = { y = 2 }` | `{ y = 2 }` | `{ x = 1, y = 2 }` | To drop `x`, `a = null` before the last line |
| `a = 1`, `a = ${?UNSET1}`, `a = ${?UNSET2}` | `a` is missing | `1` | Remove `a = 1` |
| `${?a . b}` | finds what `a.b = 1` sets | finds what `a . b = 1` sets, or nothing | `${?a.b}` |

**Configs that no longer load:**

| In a config | Write instead |
| --- | --- |
| `path = ${p}:/extra`, `addr = host:80`, `a = x=y` | Quote the `:` or `=`: `${p}":/extra"`, `"host:80"`, `"x=y"` |
| A tab or another control character inside `"…"` | An escape, `"a\tb"` |
| `a = -.5e+3` | `a = -0.5e+3` |
| `b = ${a}`, where `a = ${?UNSET}` has no value | `b = ${?a}`, or a default for `a` |
| `a = ${?UNSET} ${x}`, where `x` is a list or an object | No space: `a = ${?UNSET}${x}` |
| `o = { old = ${o}, v = 2 }` or `a = [${a}, x]`: a required reference to the key it is written in | Give the earlier value its own key: `o0 { v = 1 }`, `o = { old = ${o0}, v = 2 }` |
| `a = ${b.k}` on a line before `b = 5` and `b = { k = ${c} }`: an object with a substitution, over a value that is not an object | Move `a` below `b`, or remove `b = 5` |
| `a = [1] text` or `a = [1] { x = 1 }`, even if a later line sets `a` again | Remove the line |
| `+=` inside a list: `l = [{ k += 1 }]` | `l = [{ k = [1] }]` |
| `include "x.conf" b = 2` on one line | A newline or a comma before `b` |
| `${x//y}`, `${?x//y}` | `${"x//y"}`, `${?"x//y"}` |
| `${a . b}` | `${a.b}` |
| `include required(file("x.conf"))`, for a file next to the including one | `include required("x.conf")` |

**Code that calls the library:**

- `resolve_with` looks substitutions up in the source only, no longer in the
  receiver first.
- Getters on a `Config` that is not resolved: a path below a scalar or a list
  is a type error, no longer "key not found", and so is an object or a list
  read as a scalar.
- `resolve()` itself can fail with `HoconError::NotResolved` under
  `allow_unresolved`.
- A resolved `Config` merges as it did before it was resolved: an object that
  replaced a non-object value takes nothing from a fallback.
- `ResolveError` has the new field `kind`; `ResolveErrorKind::ResolutionLimit`
  marks a config with a large web of optional cycles.
- A value may nest at most 256 levels through substitutions, and a dotted key
  counts towards the 128 levels of a document.
- The doc-hidden internals of `hocon::resolver` changed.

Rarer cases, and the reasons, are in the entries below.

### Changed

- **BREAKING: `//` outside quotes inside `${…}` is a parse error
  ([xx.hocon#200](https://github.com/o3co/xx.hocon/issues/200)),** as in
  Lightbend: it starts a comment, so nothing closes the substitution. It used
  to be read as part of the path, so `${?x//y}` was silently undefined.
  **Workaround**: quote the path element, `${?"x//y"}`.
- **BREAKING: whitespace next to a dot inside `${…}` is part of the path
  ([xx.hocon#199](https://github.com/o3co/xx.hocon/issues/199)),** as in
  Lightbend and as in a key: `${a . b}` is `"a "." b"`, which finds what
  `a . b = 1` sets. It used to be dropped, so the reference read `a.b`. What
  follows the `${` and precedes the `}` is still dropped. **Workaround**: write
  `${a.b}`.
- **BREAKING: `"""…"""` inside `${…}` is a triple-quoted string
  ([xx.hocon#204](https://github.com/o3co/xx.hocon/issues/204)),** as in
  Lightbend and as anywhere else. It used to be read as the empty string `""`
  followed by another quoted string, so `${"""a\nb"""}` named the key with a
  newline; now it names the one with a backslash and an `n`. A newline and a
  `"` may now be written in it, and `${"""a"}`, which used to be `${a}`, is a
  parse error. `${"""a"""}` is still `${a}`. **Workaround**: write one pair of
  quotes, `${"a\nb"}`.
- **An unquoted path element inside `${…}` may start with `-`
  ([xx.hocon#204](https://github.com/o3co/xx.hocon/issues/204)),** as in
  Lightbend and as in a key: `${-b}` finds what `-b = 1` sets. It used to be a
  parse error unless a digit followed the `-`.
- **A triple-quoted string may be a key and an `include` path
  ([xx.hocon#207](https://github.com/o3co/xx.hocon/issues/207)),** as in
  Lightbend and go.hocon: `"""a""" = 1` is `a = 1`, and `include """x.conf"""`
  includes `x.conf`. Both used to be a parse error.
- **BREAKING: `resolve_with` looks substitutions up in the source only
  ([xx.hocon#202](https://github.com/o3co/xx.hocon/issues/202)),** as
  Lightbend does. It used to look in the receiver first: with the receiver
  `x = ${a}`, `a = 1`, a source `a = 2` gave `x = 1`, and a source without `a`
  too. Now `x` is 2, and without `a` in the source it is a `HoconError::Resolve`
  (for `${?a}`, `x` is left out).
  - A key that the source also has takes nothing from it: with the receiver
    `a += 1`, `a = [7]` in the source is read (`[7, 1]`), but with `a = ${?m}`
    and no `m`, `a` is left out.
  - A look-back still reads the receiver's own earlier value: `a = [1]`,
    `a += 2` is `[1, 2]` whatever the source holds.
  - After a partial `resolve_with` (`with_allow_unresolved(true)`) the values
    found are in place, and optional substitutions not found are left out. The
    result no longer remembers the source: a later fallback cannot read the
    source's other values
    ([#255](https://github.com/o3co/rs.hocon/issues/255)).

  **Workaround**: to look up in the receiver too, pass both as the source:
  `cfg.resolve_with(&cfg.with_fallback(&source).resolve(opts)?, opts)`.
- **BREAKING: an include that is not closed, or that is followed by
  something else on its line, is a `HoconError::Parse`
  ([xx.hocon#129](https://github.com/o3co/xx.hocon/issues/129)).** Most of
  these used to load; Lightbend rejects them. In an
  included file it is a `HoconError::Resolve` naming that file, as for any
  other parse error there.
  - Each `(` needs its `)`, and no more: `include required("x.conf"` and
    `include required("x.conf"))` are errors.
  - A newline, a `,`, a `}` or the end of the document must follow:
    `include "x.conf" b = 2` is an error. **Workaround**: a comma or a newline
    before `b`.
- **BREAKING: `include required(file("x.conf"))` looks for `x.conf` in the
  current directory ([#247](https://github.com/o3co/rs.hocon/issues/247)),**
  as `include file("x.conf")` does and as Lightbend does. It used to look next
  to the including file. An absolute path is not affected. **Workaround**:
  `include required("x.conf")` for a file next to the including one.
- **BREAKING: a new resolver — keep every assignment, and resolve `${}`
  only when a value is taken out** (the o3co resolution model, xx.hocon
  `docs/resolution-model.md`; the #67 window:
  [xx.hocon#67](https://github.com/o3co/xx.hocon/issues/67), #115, #123,
  #125–#128, #146, #150). Each key now keeps an ordered stack of all its
  assignments, built at parse time with Lightbend's fallback rules, and a
  substitution looks back at the part of its own field's stack below it,
  instead of the single saved "prior" value the resolver kept before. rs now
  gives every outcome py.hocon and ts.hocon give on the shared fixtures and
  the model corpora, apart from five number getters on padded or fractional
  strings (dr63–dr66, dr72; xx.hocon#171). Lightbend 1.4.10 is the oracle; where it gives no
  deterministic answer, E23 decides (rule 0: a field with one assignment
  makes no look-back; rule 1: a cycle that only an optional closes drops the
  first optional further out than its closing substitution; rule 2: the
  memo of abandoned work is discarded).

  **Inputs that now error** (as in Lightbend 1.4.10), with workarounds:
  - A required `${a}` whose target an undefined optional removed
    (`a = ${?unset}`, `b = ${a}`), also through an include or a path. Before,
    the reference was dropped silently. **Workaround**: `${?a}`, or give the
    optional a default.
  - A self-reference *inside* a list or object entry reads the whole field,
    not its earlier assignments, so it is a cycle (§3.2 W4: a list or an
    object entry is resolved forward; only a substitution or a
    concatenation entry looks back, W3):
    - `a = ["init"]`, `a = [${a}, "x"]`: before `[["init"], "x"]`, now
      `circular substitution: ${a}`;
    - `o = { v = 1 }`, `o = { history = ${o}, v = 2 }`: before
      `o.history.v = 1`, now `circular substitution: ${o}` (also through a
      dotted path, `r.s = …`, and through an include).

    `a = ${a} ["x"]` still gives `["init", "x"]`. **Workaround**: write the
    look-back as a concatenation.
  - A required self-reference with nothing below it is a cycle error
    (§6.2, E23-am3): `a = ${?a}foo${a}` was "self-referential … no prior
    value", now `circular substitution: ${a}`; `a = ${a}` alone is the same
    cycle error (dr06).
  - A cycle of optionals breaks where E23 rule 1 says (§6.3), and the
    required reference that needed the dropped value is undefined (§7.2
    step 4): `o = ${?k}z`, `o.y = ${?o.y}`, `k = ${?o.x}`, `k = ${k}z` was
    `{k: "z", o: {}}`, now `could not resolve substitution: ${k}` (rs#199's
    legal re-entry; the `o.y.z = ${?o.y.z}` form likewise).
  - An optional substitution with no value, then a space and a substitution
    of a list or an object: `a = ${?unset} ${x}` with `x = [1]` was `[1]`. The
    space is text, which cannot stand next to a list. **Workaround**: no
    space, `${?unset}${x}`.
  - A reference to a key of an object that holds a substitution and is written
    over a value that is not an object, if the reference is resolved first:
    `a = ${b.k}`, `b = 5`, `b = { k = ${c} }`, `c = 2` was `a = 2`.
    **Workaround**: move `a` below `b`, or remove `b = 5`.
  - A list or an object written next to text, or next to the other kind, is an
    error when the document is parsed, also if a later line replaces the value
    (`a = [1] x`, `a = 2`) — E5, as in Lightbend 1.4.10. Before, only the
    value that was kept was checked. **Workaround**: remove the line.
  - `+=` inside a list value (also inside an object that is a list element),
    and an `include` with substitutions inside a list: a `ParseError`, as in
    Lightbend's parser.

  **Values that change** (now Lightbend's, or E23's where Lightbend's
  answer depends on key names):
  - A stack of three or more assignments no longer loses its bottom layer,
    and an included file keeps the including file's earlier values
    (`a = [s]`, `include "inc.conf"` with `a += 0`: `["s", 0]`).
  - An object written over a field merges into it key by key (§2.1 F5), a
    key it writes as a scalar drops that key's earlier assignments (F2), and
    a look-back in it sees only its own key's earlier assignments (§3.2 W3):
    `o.a = "x"`, `o.prev = 0`, `o.a = ${?o.a}bar`,
    `o = {a = 1, prev = ${?o}}` was `o.prev.a = "xbar"`, now
    `o.prev = {a: 1, prev: 0}`.
  - A self-reference that goes through a substitution of an object and meets
    another assignment of its key that is not resolved yet finds nothing, as
    in Lightbend: `x = { l = [1] }`, `b = ${x}`, `b.l += 2`, `b.l += 3` was
    `[2, 3]` and gives `b.l = [3]`. The result can depend on which key is
    resolved first (`z = ${b.l}` on the first line gives `[1, 2, 3]`).
    **Workaround**: write the appends in one object, `b { l += 2, l += 3 }`,
    which gives `[1, 2, 3]`.
  - `with_fallback` keeps the receiver's keys first at every merged level,
    and a look-back in the receiver sees the fallback's value (E12, dr31 /
    dr32).

  **Under `allow_unresolved`**: a field whose stack keeps an unresolved
  entry stays unresolved as a whole, with every entry it kept (`a = ${U}`,
  `a = {x = 1}`). A lookup that such a field cannot answer is
  `HoconError::NotResolved` from `resolve()` itself, with `.path` the full
  requested path, for `${?…}` as for `${…}` (`a = ${U}`, `a = {y = 1}`,
  `b = ${?a.x}`; resolution-model §8.2 / J7). An object or a list that
  merely holds an unresolved value is joined as usual, so
  `x = {k = ${missing}}`, `y = ${x} [1, 2, 3]` is a type error (dr49).

  **BREAKING: the scalar getters on a Config that is not resolved** follow
  Lightbend's string getter (rs-D folded in; xx.hocon fixture-conventions
  "Getter assertions"): an object, a list or a kept stack with an object on
  top is a type error (`expected …`), any other value kept unresolved is not
  resolved; a path passes through the top object of a kept stack where that
  key's own value ignores fallbacks (`a = ${U}`, `a = {x = 1}`:
  `get_i64("a.x")` is 1). **A path below a scalar or a list is now a type
  error** (`expected …`, was "key not found";
  [#218](https://github.com/o3co/rs.hocon/issues/218)); below `null` it is
  still missing, as Lightbend's `ConfigException.Null`. `get` and `has`
  are unchanged.

  **A sub-config taken out with `get_config` before resolving** keeps its
  concatenations and every assignment of its keys, so it can be resolved
  after `with_fallback`: from `p { x = ${u} suffix }`, `p` with a fallback
  `u = ok` gives `x = "ok suffix"`. Before, `x` stayed an unresolved
  placeholder in the result, with no error.

  **Removed** (doc-hidden internals of `hocon::resolver`): `ResObj` with its
  `prior_values` and `reset_keys`, `ResolverValue`, `SubstPlaceholder`,
  `ConcatPlaceholder` and `merge_unresolved`. `build_tree` now returns a
  `Tree`; `resolve_tree` takes `&Tree`, and it and `resolve` return a
  `Resolved` holding the root's fields;
  errors are `HoconError`.

  **Recursion and bounds**: the resolver keeps its nesting on the heap, and
  the lazy objects it builds answer from a work list, so neither a chain of
  look-backs nor an object concatenated onto its own field N times recurses
  on the thread's stack, in any build profile: `+=` loads at any length, and
  so does `o = ${?o} { k = … }`. What still recurses is a walk over one
  value's own nesting (converting or dropping a result), and that is now
  limited: **the value of a substitution may nest at most 256 levels**
  (objects, lists, and what `allow_unresolved` keeps), so that inside
  128 levels of a document it fits a 2 MiB thread in a debug build too.
  (Included files and dotted keys can still add levels beyond those 128, as
  before.) Past it the resolve fails with `resolved value nested too
  deeply: more than 256 levels of objects and lists` at a substitution on
  the chain. This covers a chain of keys that each nest the one before
  (`a1 = [${a0}]`, `a2 = [${a1}]`, …), which had no limit and could abort the
  process ([#245](https://github.com/o3co/rs.hocon/issues/245)); such a
  chain of more than 256 keys that loaded on a large enough stack is now an
  error. It replaces #228's limit, which counted the lines of one key that
  refer to it anywhere but first, up to 1,000: a key whose value stays flat
  (`a = [x] ${?a}`) now loads at any length, and one that nests
  (`o = { prev = ${?o} }`) more than 256 levels is an error with the new
  message, also where a later object hides some of those levels (#220,
  [#230](https://github.com/o3co/rs.hocon/issues/230)).

  **Limits after a cycle break** (resolution-model §10.3). Optional
  substitutions that form a cycle (`a = ${?b}`, `b = ${?a}`) resolve, but a
  dense web of them, or a ring that doubles its value on every lap, can need
  unbounded work. From such a break until the outermost substitution around
  it finishes, lookups and the values built are counted; the counts add up
  over all such cycles of one resolve. A resolve may count at most 100,000
  lookups, and 10,000 weight units per value of the document (a unit is a
  value, or 16 bytes of a string). Past either it fails with a `ResolveError` whose new
  field `kind` is `ResolveErrorKind::ResolutionLimit` and whose message
  starts with `resolution limit exceeded after a cycle break`; every other
  `ResolveError` has the kind `Other`. A document without such a cycle is
  never limited; `x = ${?x}` and `${?ENV}` overrides are not such a cycle.

  These replace rs#199's bounds ("substitution cycle too complex", "resolved
  value too large"), which stayed on for the whole document after the first
  cut:
  - documents those bounds refused now load, for example two keys that read
    each other eight times, a 16-key ring of lists, or a large document that
    holds one harmless cycle;
  - **a config that loaded can now be an error**: one whose cycles together
    count more than 100,000 lookups. Examples are many small webs of cycles,
    or `copy = ${app}` written before an `app` that holds a real cycle and
    more than 100,000 substitutions (written after `app`, it loads). The old
    work bound was 5,000,000 units.

### Fixed

- **BREAKING: a resolved `Config` merges as it did before it was resolved**
  ([xx.hocon#67](https://github.com/o3co/xx.hocon/issues/67), E12 decision 5),
  as in Lightbend. Resolving used to lose two things that `with_fallback` and
  `resolve_with` need:
  - **An object that replaced a non-object value takes nothing from a
    fallback.** `a = null`, `a = {x = 1}` with a fallback `a { helper = 0 }`
    is `{a: {x: 1}}`; it was `{a: {helper: 0, x: 1}}` once the first
    `Config` was resolved. This also holds for a `Config` taken out with
    `get_config`: `get_config("a")` of this document ignores every fallback.
    **Workaround**: to let the fallback's keys in, remove the earlier
    non-object assignment.
  - **Unquoted whitespace is still dropped after a list or an object.** With
    `x = ${?p} ${?q}` resolved first and both undefined, `a = [1]${x}` merged
    over it is `[1]`; it was a type error.
  - **`resolve_with`** keeps both for the receiver's values, and a source's
    object does not pass on that it ignores fallbacks.
- **BREAKING: a dotted key counts towards the 128-level nesting limit
  ([#205](https://github.com/o3co/rs.hocon/issues/205)).** `a.b.c = 1` nests
  as deep as `a { b { c = 1 } }`, but was not counted, so a key of a few
  thousand segments overflowed the stack and ended the process. A document
  that nests more than 128 levels this way is now the same
  `document nests deeper than 128 levels` parse error as with braces. The array
  that `+=` puts its value in counts too. A dotted key also takes less stack:
  about 90 segments were enough to abort a debug build on a 2 MiB thread.
  **Workaround**: none; such keys are far deeper than any real config.
- **BREAKING: a `:` or `=` after a value is now a parse error, as in
  Lightbend ([#212](https://github.com/o3co/rs.hocon/issues/212), S8.1).**
  `a = x:y`, `a = x=y`, `a = 1:2`, `a = [x:y]` and `b = ${a}:x` read the
  character as part of the value; HOCON allows it only inside quotes. The
  error points at the character. The form to look for in existing configs is
  a search path extended without quotes, `path = ${path}:/extra`.
  **Workaround**: quote the value (`a = "x:y"`), or the part with the
  character (`path = ${path}":/extra"`).
- **BREAKING: `-+= 2` and `-e+= 2` are now parse errors, as in Lightbend
  ([#208](https://github.com/o3co/rs.hocon/issues/208)).** A `-` starts a
  number there, and the number takes the `+`, as in `1+= 2`.
  **Workaround**: write a space before `+=` (`- += 2`).
- **BREAKING: an include cycle through a `..` path is now an error
  ([#192](https://github.com/o3co/rs.hocon/issues/192)).** With `a.conf`
  including `sub/b.conf` and that file including `../a.conf`, the cycle was
  not seen, because each round spelled the path differently
  (`sub/../sub/../…`). The files were read again until the path was too long
  for the system, and the last include was then dropped as missing. It is now
  `circular include`, as other include cycles are. **Workaround**: remove one
  of the two includes.

- **A `\uXXXX` surrogate-pair escape in a quoted string is now one character
  ([xx.hocon#134](https://github.com/o3co/xx.hocon/issues/134)).**
  `"\uD83D\uDE00"` reads as U+1F600, as in Lightbend and JSON, in values,
  keys, include file names and substitution path elements. It was an `invalid
  unicode escape` parse error. An unpaired surrogate is still rejected with
  that error (S1.2.6), since a Rust `String` cannot hold one.


- **BREAKING (xx.hocon#168): U+0085 (NEL) is no longer treated as
  whitespace, matching Lightbend; previously a trailing NEL on an unquoted
  value was trimmed.** HOCON whitespace is exactly Lightbend's 29 code points,
  and NEL is not one of them: it is an ordinary character of an unquoted run.
  The lexer trimmed an unquoted run with `str::trim_end`, which also drops
  NEL. Now `a = x<NEL>` is `"x<NEL>"` (was `"x"`), the key `a<NEL> = 1` is
  `a<NEL>` (was `a`), `[<NEL>]` is `["<NEL>"]` (was `[""]`), `1<NEL>` is the
  string `"1<NEL>"` (was the number 1), and `${a}<NEL>${a}` is `"1<NEL>1"`
  (was `"11"`). Likewise `true<NEL>` and `null<NEL>` are strings (were a
  boolean and null), `"x"<NEL>` is `"x<NEL>"` (the NEL starts an unquoted run
  joined onto the quoted string), and `include<NEL>"f.conf"` is no longer an
  include: `include<NEL>` is an ordinary key, so the line is a parse error.
  The same change applies to a whole-number float string read as
  an integer. `get_i64`, `HoconValue::as_i64` and the serde integer path
  trimmed it with `str::trim`. They now trim only code points up to U+0020,
  as Lightbend's `Double.parseDouble` does, so only non-ASCII whitespace is no
  longer trimmed: `"1.0<NEL>"`, `"1.0<NBSP>"`, `"1.0<U+2028>"` and the same
  with any other non-ASCII whitespace around the number are WrongType
  (`expected i64`, was 1), as in Lightbend. `"1.0 "`, `"1.0\t"` and
  `"1.0"` are still 1. Workaround: remove the stray NEL or non-ASCII space.
- **`tokenize`'s substitution token text now lexes back to the same path
  ([#215](https://github.com/o3co/rs.hocon/issues/215)).** The token's `value`
  now quotes every segment that would not lex back unquoted: one that
  contains HOCON whitespace or a character an unquoted path cannot hold. Before, it quoted only an empty
  segment, or one with `.`, `"`, `\`, a space, a tab, or whitespace at either end as `str::trim`
  defines it. So `${"a:b"}`, `${"a<NBSP>b"}` and `${"<BOM>a"}`
  came out unquoted, and `${"a<NEL>"}` came out quoted. A quoted segment
  also escapes C0 controls (`\u00xx`); before, a tab or another control
  character was written raw. Parsing is unaffected: the parser reads the path
  segments, not this text.
- **BREAKING (extra-spec E8, xx.hocon#140): an unquoted run that starts with
  `-.` is text again, not a number**, as in Lightbend 1.4.10
  (lightbend/config#861) — the same as a run that starts with `.`. Lightbend
  1.4.9 and earlier, and every rs 1.14.x release, read `-.5` as `-0.5`. This
  applies wherever a run starts with `-.`: values, keys, concatenations,
  arrays and unit values. `a = -.5` is now the string `"-.5"` (was the
  number -0.5); so are `-.5e3` (was -500) and `-.5e999` (was an overflow
  error). `a = -.5e+3` is now a parse error (was -500): the run is not a
  number and contains `+` (E8 step 4). So are `a = x -.5e+3` (was the string
  `"x -.5e+3"`), `a = -.5e+3ms` and the key `-.5e+3 = 1`. `get_f64` still
  reads the string `"-.5"` as -0.5. Every other number reads as before
  (`-0.5`, `-5.`, `-1.5e+3`). Workaround: write the leading zero,
  `a = -0.5`.
- **A YAML float that HOCON does not spell as a number now round-trips
  through `render_hocon`.** The YAML adapter kept the YAML text as the number's
  raw text, so `.5`, `.5e3` and `+1.5` rendered bare and read back as the
  string `".5"` (or a parse error for `+1.5`); since xx.hocon#140 above, so
  would `-.5`. The adapter now drops a leading `+` and writes the missing `0`
  (`.5` → `0.5`, `-.5` → `-0.5`, `+1.5` → `1.5`), keeping every digit, so the
  value is unchanged. `get_string` on such a value returns the new text
  (`"0.5"`, not `".5"`), a `0.5`-style number as go, ts and py produce.
  Lexemes HOCON already reads as numbers (`1.`, `1.50`, `1e5`) are kept as
  written.

- **BREAKING (S1.2.4, xx.hocon#130): a raw C0 control character
  (U+0000–U+001F) inside a double-quoted string is a parse error**, as JSON
  and Lightbend 1.4.9 reject it. Only a raw newline was
  rejected before; a tab, CR, U+0001, U+001F or NUL was accepted. This applies
  wherever a quoted string can appear: values, keys, `${"..."}` paths and
  `include "..."`. The error names the character and points at it:
  `ParseError at 1:7: unescaped control character U+0009 in quoted string;
  use a backslash escape (\u0009)`.
  **Workaround**: write the character as an escape (`\t`, `\r`, `\b`, `\f`
  or `\u0001`). For a value, a triple-quoted string (`"""..."""`) also
  works, since it keeps control characters verbatim. Unquoted strings, DEL (U+007F) and C1 (U+0080–U+009F) are unchanged and still
  accepted.
- **`Config::render_hocon()` escapes every C0 control** (xx.hocon E18 decision 5), in values
  and keys, using the five short forms `\b \f \n \r \t` and lowercase `\u00xx`
  for every other U+0000–U+001F. LF, CR and TAB were already written as
  `\n \r \t`; the other C0 controls were written raw, which the parser now
  rejects. A multi-line string value is triple-quoted only when its
  only C0 characters are LF and TAB. DEL and C1 are still written verbatim.
- **`Config::render_hocon()` never triple-quotes a key** (xx.hocon E18
  decision 3): a key that cannot be bare always takes the escaped
  double-quoted form, so a key holding LF renders as `"multi\nline key"`.
  Before, it was triple-quoted, which no release up to 1.14.x reads back as a
  key (`expected key, got TripleQuotedString`).

## [1.14.6] - 2027-01-01

**Patch.** Overriding several keys of one object from the environment no
longer loses the defaults of the variables that are not set. A config that had
lost a default this way gets it back, so its values can change. Not all such
cases are fixed: the entry below lists those that can still lose the default.
No API is added.

### Fixed

- **Overriding several keys of one object from the environment lost the
  defaults of the variables that are not set
  ([#200](https://github.com/o3co/rs.hocon/issues/200)).**

  ```hocon
  db { host = localhost, port = 5432 }
  db.host = ${?DB_HOST}   # unset
  db.port = ${?DB_PORT}   # unset
  url = "jdbc://"${db.host}":"${db.port}
  ```

  gave `jdbc://:5432`, and `db.host` was gone; it is now
  `jdbc://localhost:5432`, as in Lightbend and go.hocon. A value that is lost
  no more can also show where the config had come to rely on its absence.
  These cases can still lose the default, until the resolution model of
  [xx.hocon#67](https://github.com/o3co/xx.hocon/issues/67) replaces this one:
  - the same key is overridden twice (`db.host = ${?A}`, `db.host = ${?B}`);
  - the default is an object or itself built from a substitution;
  - the override's path starts with a root key of the config
    (`db.host = ${?env.host}` in a config with an `env`);
  - the override comes after an `include` in the same file.

## [1.14.5] - 2027-01-01

**Patch.** Some configs silently got a wrong value: most notably, what `b =
${x}` gives was lost when two or more later lines such as `b.c = 1` added to
`b`. If that `${x}` has no value, such a config now fails, as in Lightbend,
instead of loading without it. Not all such cases are fixed: other merges of
three or more values can still lose the lowest
([xx.hocon#125](https://github.com/o3co/xx.hocon/issues/125)). Nested
objects merged over each other no longer take time and memory that double
with every level of nesting, which let a small file exhaust the memory.
Where the objects hold substitutions, a document that needs too much of this
work now fails with a `ResolveError`. No API is added.

### Fixed

- **A key that reads a self-referential key declared elsewhere could silently
  get a wrong value
  ([#236](https://github.com/o3co/rs.hocon/issues/236)).** `out = ${a.b}`
  before `a.b = [1]`, `a.b += 2`, `a.b += 3` and `a.c = 0` gave `[3]`; it is
  now `[1, 2, 3]`, as in Lightbend. When a reference comes back to a key that
  is being resolved, its value is what that key was before. That previous
  value is now always the key's own:
  - A field of the same name next to the reference, or inside the object it
    points at, is no longer used. `sink { a = "x", a = 0, out = ${a} }` read
    `sink.a`'s old value when the root `a` refers to itself.
  - A self-reference is applied once. `out = ${a.b}` could give `"x!!"` for
    `a.b = "x"`, `a.b = ${a.b}"!"`.
  - An undefined `${?x}` falls through to the value below it, instead of
    dropping the key that reads it.
  - A key with no previous value no longer yields the whole previous object
    around it.
  - Some valid configs of this shape failed with `circular substitution`, or
    with a type mismatch in a concatenation. They load now.

  The self-referential key itself read correctly in these cases. A few configs
  Lightbend rejects also load where they failed before: a required `${x}` whose
  target ends up undefined is still dropped silently
  ([xx.hocon#123](https://github.com/o3co/xx.hocon/issues/123)).

- **Nested objects merged over each other could take time and memory that
  doubled with every level of nesting.** Each merge kept a full copy of the
  lower object, with the copies already inside it. A file of 20 lines such as
  `a.b.….k1 = 1`, 20 levels deep, used gigabytes. Previous values are now
  shared, and an object that holds no substitution (and no concatenation of
  objects or arrays) keeps none, so such files load at once. Other objects
  still need their previous values. A document that needs too many of them now
  fails with `too many overridden values to resolve`, normally within seconds,
  instead of running on. At ten levels of nesting, 60 lines that each hold a
  substitution load as before.
- **`b = ${x}` was lost when two or more later lines added to `b`.** With
  `x = { k = 1 }`, the lines `b = ${x}`, `b.c = 1` and `b.d = 2` gave
  `{ c = 1, d = 2 }`; `k` is now there too. If `${x}` has no value, resolving
  now fails, as it already did with one such line. This covers later lines
  without substitutions; other merges of three or more values can still lose the
  lowest ([xx.hocon#125](https://github.com/o3co/xx.hocon/issues/125)).
- **`with_fallback` on unresolved configs could bring back a value that the
  fallback itself had replaced.** With the fallback `a.x = 9`, `a = 5`, an
  object `a` in the receiver still got `x = 9`. A receiver with `a.x = 1` and
  `a.y = 2` also lost what `a = ${d}` below another `a` object in the fallback
  gives; if that `${d}` has no value, resolving now fails, as it already did
  for `a.x = 1` alone.
- **An overridden value could still be read after the key was set again.** For
  example `out = ${?p.q.r}` still read `p.q.r = 1` after `p.q = v` replaced
  the object around it (`p` here). If that object holds a substitution, the
  old value is still read.

## [1.14.4] - 2026-11-30

**Patch.** A stray `}` at the top level of a document without root braces is
now a parse error, as in Lightbend, instead of silently dropping the rest of
the document (#211). A long chain of `+=` appends to one key no longer aborts
the process with a stack overflow (#220): such chains stay one level deep and
load at any length. A chain that still nests (`a = [x] ${?a}`,
`o = { prev = ${?o} }`, `s = ${?s} ${x}`) now fails past 1,000 levels on one
key with a `ResolveError` instead of an abort. The limit is set from theory,
and the check is deliberately conservative, so a line on top of a chain
already at the limit can fail early. Every valid config reads the same,
except such a nesting chain of about 1,000 levels or more, which could load
before on a large enough stack.

### Fixed

- **A stray `}` at the top level of a document without root braces
  silently dropped the rest of the document
  ([#211](https://github.com/o3co/rs.hocon/issues/211)).** `a = 1` / `}` /
  `b = 2` loaded as `{"a":1}` with no error; `a = [1]}[2]`, `a = 1}`,
  `a = foo}bar` and a leading `}` also loaded with everything after the `}`
  dropped. ts.hocon and go.hocon already rejected these. The root's field
  loop stopped at the `}`, and nothing checked that it had reached the end of
  the document. Such a document
  is now a `HoconError::Parse` `unbalanced close brace '}' with no open
  brace`, as in Lightbend, at the position of the `}`. In an included file it
  is reported as a `HoconError::Resolve` naming that file, as other parse
  errors in includes are. Documents with root braces were already checked and
  are unchanged. Only malformed input changes: every valid config reads the
  same.

- **A long chain of `+=` appends to one key aborted the process
  ([#220](https://github.com/o3co/rs.hocon/issues/220)).** `a = []` followed
  by `a += 1`, `a += 2`, … overflowed the stack (`fatal runtime error: stack
  overflow`, `SIGABRT`) at about 4,000 lines on a 2 MiB thread stack (what
  Rust gives a spawned thread) in a release build, at 16,000 on 8 MiB, and
  sooner in a debug build. Many includes that each append to the same list
  build the same chain. `a += x` is `a = ${?a} [x]`, and each line folded the
  key's previous value into the new one a level deeper, so the resolver's
  recursive walks went as deep as the chain was long.
  - When a line starts with the self-reference, as `+=`, `a = ${a} [x]` and
    `s = ${?s} x` do, the previous value's pieces now go in its place instead
    of nesting, so the chain stays one level deep however long it is. Such a
    chain that crashed now loads; one that loaded before reads the same
    value. This applies when the splice provably resolves the same way: the
    chain has a list or object literal (every `+=` does), or the rest of the
    line is plain text.
  - Every other chain nests one level per line: the self-reference later in
    the line (`a = [x] ${?a}`), inside an object or list
    (`o = { prev = ${?o} }`, `a = [${?a}, x]`), or first but with no list or
    object literal and a substitution after it (`s = ${?s} ${x}`). Past 1,000
    levels it is now a `HoconError::Resolve` `self-referential value too deep
    to resolve` naming the key, at the line (or include) that passes the
    limit, instead of an abort. The check is deliberately conservative: it
    counts a level that the fold may later remove (a splice, or a
    `${key.x}` that picks a shallow part), so once the key's previous value
    is close to 1,000 levels deep it can reject a line that would not have
    deepened it. It never lets a chain past 1,000. Why 1,000:
    theoretically, the stack one level costs times the levels allowed has to
    fit the 2 MiB that Rust gives a spawned thread, with a margin. A level is
    a handful of resolver frames, about 0.5–1 KiB in a release build, so
    1,000 levels theoretically use at most about 1 MiB, half of that stack.

  **Behaviour change.** Every config that loaded before reads the same,
  except a chain of the second kind about 1,000 levels deep or more on one
  key, such as `a = [x] ${?a}`, `o = { prev = ${?o} }` or `s = ${?s} ${x}`
  written about 1,000 times or more. It could load before on a large enough
  stack, and now gets the error. `+=` chains on their own never count
  towards the limit; a `+=` line on top of a nesting chain already at the
  limit can fail with it, because the check is conservative. A document whose
  chain of the first kind already failed may report a different one of its
  errors, or the same error at the position of a later line; with
  `allow_unresolved`, one whose failing chain also holds a missing
  substitution may now load unresolved and fail when resolved later.

## [1.14.3] - 2026-11-28

**Patch.** A substitution cycle written twice (`a = ${?b}` / `b = ${?a}`,
twice) no longer aborts the process with a stack overflow (#199). Such a
cycle now resolves as Lightbend does (`{}` for the optional form, a
`ResolveError` for the required one), and resolution after a cut cycle is
bounded in work, nesting and value size. Every config that loaded before
reads the same; only inputs that aborted now load or fail with an error.

### Fixed

- **A substitution cycle written twice aborted the process
  ([#199](https://github.com/o3co/rs.hocon/issues/199)).** `a = ${?b}` /
  `b = ${?a}` written twice overflowed the stack (`fatal runtime error: stack
  overflow, aborting`, not a returned error); so did the required form, longer
  cycles, nested paths, and cycles through nested objects. While a key was in
  progress, the resolver resolved its saved prior, and that prior could reach
  another in-progress key and resolve that key's prior in turn, forever. A
  re-entry in an unchanged state (the same keys in progress, the same
  prefix-prior guards, the same relevant field path) is now treated as an
  unbreakable cycle: an optional substitution is nonexistent and a required
  one is a `ResolveError`, as in Lightbend (`{}` and `UnresolvedSubstitution`
  for the input above). Every input that loaded before reads the same; only
  inputs that aborted now load or fail with an error. Some of those still
  differ from Lightbend (cycles through string concatenation or nested
  objects); that is left to the resolver redesign in o3co/xx.hocon#67 / #125,
  which replaces this interim guard. A cycle through nested objects could
  also build an exponentially large value before the guard stopped it (an
  8-line input spent tens of seconds). Once the guard has cut a cycle,
  resolution now fails with `resolved value too large` when the values it
  produces or copies exceed 10,000 nodes per node of the document, capped at
  2,000,000 (string and key text count too, so a ring of arrays or strings
  that doubles on every lap is stopped while it is being built). After a cut,
  resolution also fails with `substitution cycle too complex to resolve` past
  a fixed amount of work or 1,000 nested substitutions, which bounds cycles
  that re-explore without growing any value. A cut only happens on
  an input that aborted before, so no config that loads is affected: large or
  deeply nested acyclic configs are never charged.

## [1.14.2] - 2026-10-17

**Patch.** Opt-in `require_unit` variants of the serde duration, bytes and
period helpers refuse a value that does not name its unit (xx.hocon E22).
The existing helpers and the getters are unchanged.

### Added

- **serde: `require_unit` variants of the unit helpers refuse a value that
  does not name its unit** (port of
  [ts.hocon#233](https://github.com/o3co/ts.hocon/issues/233)):
  `hocon::serde::duration::require_unit`, `hocon::serde::bytes::require_unit`
  and `hocon::serde::period::require_unit`, each with its own `::option`
  (`#[serde(with = "hocon::serde::duration::require_unit")]`). A number
  (`ttl = 30`) or a string of the number alone (`"30"`, what an environment
  variable gives) otherwise reads in the default unit (milliseconds, bytes,
  days), which turns a key migrated from `ttl-seconds = 30` to `ttl = 30`
  into 30 ms without a word. Through `require_unit` such a value is a decode
  error at the key (`duration must name its unit`, `byte size …`,
  `period …`, without the value), and `30s`, `"30 s"`, `64KiB`, `2w`,
  `"1e3ms"` read as before. The value is read first, so one that does not
  read keeps its own error. Whether a unit is named follows the readers' own
  split, so `"1e3"` names none and `"0.5G"` does; the check is the same where
  serde buffers the input (`#[serde(flatten)]`, untagged and internally
  tagged enums) and with other self-describing deserializers. The existing
  helpers and the getters are unchanged.

## [1.14.1] - 2026-10-16

**Patch.** Serde decoding reads an environment-variable string in two more
positions (elements of a numeric-keyed object read as an array, and number /
bool / char / enum map keys), and the README says where serde's buffering
keeps a string a string. No value of a standard type that decoded on 1.14.0
changes; one behaviour change for a custom map-key type is named below.

### Fixed

- **serde: a numeric-keyed object read as an array coerces every number
  type.** For `Vec<u16>`, `Vec<i32>`, `Vec<f32>`, `Vec<char>` and the other
  narrower types (and structs holding them), an element of a numeric-keyed
  object read as an array (S15, `a { "0" = ${?PORT} }`) refused a string such
  as `"5"`: these types went through `deserialize_any`, which hands a string
  over as a string. They now coerce as `i64`, `u64` and the borrowed path
  always did. `-0` keeps reading as 0 for the unsigned types there, and now
  does in every position (`port = -0` as `u16` was refused).
- **serde: a map key type that is a number, a bool, a char or a unit-variant
  enum parses the key.** `HashMap<u16, _>`, `BTreeMap<i64, _>`,
  `HashMap<bool, _>`, `HashMap<char, _>`, `HashMap<f64, _>`, a newtype key
  (`struct Port(u16)`, `struct Name(String)`) and, in an ordinary object, a
  unit-variant enum key (`HashMap<Color, _>`) refused every key, since an
  object key is always a string. The key is now parsed as the key type with
  `str::parse` (like serde_json's map keys; a bool key is `true` or `false`).
  A key that does not parse reaches the key type as a string, as every key
  did before, so a key type that also takes a string still gets one, and a
  plain number key type reports the error at that key (`m.http`). String
  keys are unchanged. **Behaviour change for a custom key type** whose
  `Deserialize` asks for a number (or bool) but also accepts a string: a key
  that parses now arrives as the number, so `"80"` and `"080"` become one key
  (the later wins) where 1.14.0 handed both over as strings. Standard key
  types refused such keys before.

### Documented

- **serde: where a string is not coerced.** The README now says that a
  string is read as the number, bool or char a field asks for everywhere
  except where serde buffers the value before it knows the field's type
  (`#[serde(flatten)]`, untagged and internally tagged enums): there a string
  stays a string, so `"8080"` from an environment variable is refused by a
  number field. It names the workarounds (an unquoted number, `true` or
  `false`; an adjacently tagged enum with the tag before the content;
  `deserialize_with`) and how a map key is parsed.

## [1.14.0] - 2026-10-16

**Minor, with two BREAKING parse changes** (released as a minor by decision;
see **Fixed**): an unquoted `+` that is not an exponent sign is now an error
(S8.1 / E8 `us15`; quote the value), and a numeric literal that overflows
f64 is an error (E19). Unit values gain exact decimal arithmetic (E20,
including exponent forms), one duration range (E21), and serde helpers;
serde decode errors now name the failing key.

### Added

- **Unit values accept exponent forms** (extra-spec E20, xx.hocon#111), as
  Lightbend does: `"1e+5ms"` is 100 s, `"1.5e2s"` 150 s, `"1E3"` 1000 ms,
  `"1e-3s"` 1 ms, `"1e3kB"` 1000000 bytes, `"2E2KiB"` 204800. The unit is now
  taken as the trailing run of letters (Lightbend `getUnits`), so `1E` is
  still one exabyte; the number is read exactly, and a huge exponent is an
  immediate error (`"1e400s"`, E21) or zero (`"1e-400s"`) without building
  the power of ten. Periods stay integer-only (`"1e2d"` is an error). Only
  values that were rejected before are affected.

- **Serde helpers for HOCON unit values** (xx.hocon#102):
  `hocon::serde::duration`, `hocon::serde::bytes` and `hocon::serde::period`,
  for `#[serde(with = "...")]`, each with an `::option` variant (`null` →
  `None`; add `#[serde(default)]` for a missing key). They read `30m`,
  `64KiB` and `2w` with the same rules as `get_duration` / `get_bytes` /
  `get_period` — both go through one reader — so bare numbers keep the
  getters' meaning (ms / bytes / days), byte sizes are non-negative and
  periods integer-only. `bytes` reads into any `T: TryFrom<i64>`, so the
  field type sets the range (`u8` rejects `1k`). A HOCON value reads exactly
  as through the getter: the HOCON deserializers hand the helpers a number's
  source text. Where serde buffers the input (`#[serde(flatten)]`, untagged
  and internally tagged enums) the helpers read the same values as the
  getter, except for a number literal that is not an i64 integer and has
  more than 15 significant digits: it is buffered as the nearest double, so
  it can read slightly differently, and near the top of the range the
  getter can accept what the buffered helper rejects; and a negative number
  that underflows the double (`-1e-400`) is buffered as `-0.0`, so a
  duration reads it as zero where the getter reports a negative duration.
  The error path stops at the buffered object. With another self-describing deserializer
  (serde_json, …) a number is read from its value: an integer as an
  integer, a float as a float.

### Changed

- **Unit arithmetic is exact decimal** (extra-spec E20, xx.hocon#103;
  deliberate divergence from Lightbend for durations). The number of a unit
  value is read from its source text as an exact decimal and multiplied by
  the unit exactly, then truncated toward zero (at the nanosecond for a
  duration). `1.001s` is now exactly 1001 ms (Lightbend, and rs until now:
  1000999999 ns), `2.3h` exactly 8280000 ms, `1.001kB` 1001 bytes (was 1000;
  Lightbend parity). It applies to strings with and without a unit (S18.4),
  to number values (S18.1), and to every byte unit including Z / Y. A
  number-valued byte size is no longer integer-only: `b = 1.5` reads 1 and
  `b = 1e3` 1000 (both were errors; Lightbend `longValue()` agrees). A
  number value now reads by its value, not its spelling: `2.05e0` and `2.05`
  give the same duration (they could differ by a nanosecond), so a buffered
  serde helper reads what the getter reads. A negative number value that is
  not an i64 integer (`-1.5`, `-2e-14`) now reports `negative duration`
  (was `invalid duration`).
- **One duration range** (extra-spec E21, xx.hocon#105; deliberate
  divergence from Lightbend, which saturates). A duration is accepted up to
  what `std::time::Duration` holds (`u64::MAX` seconds + 999,999,999 ns),
  however it is spelled, and is an error past it — never saturated or
  wrapped. Before, a string stopped at `u64::MAX` nanoseconds (~584 years)
  while a number reached further; strings past 584 years now read. An
  overflowing string reports `duration too large` (was `invalid duration`).
- **Serde decode errors now name the failing key** (xx.hocon#102).
  `DeserializeError` gains a `path` field — a HOCON path relative to the
  deserialized value (`server.port`, `servers[0].host`, `m."web.api"`; empty
  when the failure concerns the value itself) — and its `Display` reads
  `HOCON deserialization error at server.port: …`. `Config::get_as` joins it
  onto its lookup path, rendered in the same form (`ConfigError.path` =
  `app.servers[0].port` instead of `app.servers`), and `from_str` / `from_file` report it in `ConfigError.path`
  instead of an empty string. Code that compared `ConfigError.path` from
  these calls against the looked-up path, or matched on the `Display` text,
  sees the longer path. Where serde buffers the input (`#[serde(flatten)]`,
  untagged / internally tagged enums) the path stops at the buffered value
  (a serde limitation).

### Fixed

- **BREAKING (S8.1 + extra-spec E8 step 4, `us15`): outside quotes, `+` is
  accepted only as the exponent sign of a number literal; anywhere else it
  is a parse error** pointing at the `+`, as in Lightbend 1.4.6 ("Reserved
  character '+'"). rs accepted `a = 1e+x`, `a = 1+2`, `a = abc+1`,
  `a+b = 1`, `a.1e+5 = 1` as strings / keys — and with them unquoted
  semver build metadata (`1.0.0+build`) or offsets (`2026-10-16+09:00`). Still accepted: numbers
  (`1e+5`, `-1.5e+3`), a number followed by text (`1e+5ms` → the string
  `"1e+5ms"`), a number key (`1e+5 = 1`), the `+=` operator and
  quoted text. Workaround: quote the value or key (`a = "1e+x"`,
  `"a+b" = 1`). A number key written right against `+=` (`1+= 2`) is an
  error too, as in Lightbend (the number run takes the `+`); write
  `1 += 2`.
- Number-lex also starts at `-.` followed by a digit, as in Lightbend:
  `a = -.5` is now the number -0.5 (was the string `"-.5"`; its raw text and
  `get_string` are unchanged), and `-.5e+3` the number -500.
- **BREAKING (extra-spec E19, xx.hocon#97): a numeric literal whose magnitude
  overflows the f64 range (`1e999`) is now a parse error** instead of silently
  becoming `inf` — a value HOCON cannot render or re-parse as a number
  (Lightbend's own render → re-parse turns it into the string `"Infinity"`),
  and which the serde path silently degraded to `null` in a `serde_json`
  target. This aligns rs with go, which has always errored here; a deliberate,
  documented divergence from Lightbend. Underflow (`1e-400`) still reads as
  `0`. Workaround for configs that carried such a literal as data: quote it
  (`a = "1e999"` stays a string).
- The serde deserializers now refuse a non-finite `f64` loudly
  (`DeserializeError`) instead of letting `serde_json` degrade it to `null` —
  defense in depth for number scalars constructed programmatically, which the
  parser fix above cannot reach.
- `Config::get_duration` no longer panics on a bare number of milliseconds
  that comes to exactly 2^64 seconds (`d = 18446744073709551616000`); it
  returns `duration too large`, like every larger value already did.

## [1.13.1] - 2026-08-26

### Fixed

- The JSON5 adapter no longer rejects a float literal that underflows f64
  (`1e-400`): it now reads it as `0`, matching the go/ts/py siblings and the
  dialect owner (JS `Number`). The rejection came from over-generalizing Go's
  `strconv.ParseFloat` range error, which only fires on overflow. Overflowing
  literals (`1e999`) are still errors (spec F0.6).

## [1.13.0] - 2026-08-19

### Fixed

- **BREAKING (spec fix, S21.2–S21.3): byte units now match the Lightbend
  reference exactly.** The kilo-decimal spelling is `kB` — the old `KB` key
  (which Lightbend rejects) is now an error, and the case-sensitive table
  gains the missing units: `PB`–`YB`, `PiB`–`YiB` (+ long forms) and
  single-letter `Z`/`z`/`Y`/`y`; the bare byte unit gains its `b` spelling.
  Multipliers past i64 (ZB, YB, Zi, Yi) route through the float path, where
  any count ≥ 1 overflows exactly as it does in Lightbend (probe
  2026-08-18). Part of the four-impl units audit.
- **BREAKING (spec fix, S19): the duration parser no longer accepts
  `w`/`week`/`weeks`.** The spec's duration unit list ends at days and the
  Lightbend reference rejects `"1w"`; weeks remain valid in the Period
  format (`get_period`), which matches Lightbend's `parsePeriod`.

- **BREAKING (spec fix, S9.2): a triple-quoted string whose content starts
  with a newline now preserves it** (`"""<LF>hello"""` → `"\nhello"`, was
  `"hello"`). The lexer stripped the leading newline; the Lightbend reference
  preserves every character between the quotes (probe 2026-08-18). Surfaced
  by the py.hocon spec-verification wave — the same port bug ships in
  ts.hocon and py.hocon fixes in lockstep.
- **BREAKING (spec fix, S13.12): an undefined optional substitution in array
  element position is now omitted** (`[1, ${?missing}, 3]` → `[1, 3]`, was
  `[1, null, 3]`). Spec HOCON.md L635 and the Lightbend reference both drop
  the element; a literal `null` element is unaffected. The previous ✅ cited
  a fixture with no array-element case.

- **BREAKING (spec fix, S13a.12): a substitution whose target lies inside the
  field being defined (`foo : ${foo.a}`) now resolves against the field's
  "below" value — the merge of the stack beneath the substitution — instead of
  the final tree.** The spec example `foo:{a:{c:1}}; foo:${foo.a}; foo:{a:2}`
  now yields `{a:2, c:1}` (was `{a:2}`, dropping `c`), and the two-layer form
  now resolves instead of erroring. A required prefix self-ref with nothing
  below errors with the undefined classification; an optional one vanishes
  transparently. The rule applies only in value-stack positions — an
  object-interior sibling reference (`a = { x = ${a.p.v} }`) keeps S13a.14
  lazy final-tree semantics. Found by a cross-impl probe — all four siblings
  shared the gap and the fixes land in lockstep.

### Added

- **`adapters::json5` — JSON5 documents mounted as HOCON (spec F3.3).** The
  accepted grammar is JSON5 1.0.0 as defined by the reference implementation
  (the json5 npm package), the dialect owner F3.3 tracks. A hand-rolled
  scanner and recursive-descent parser behind the new `adapters-json5`
  feature, with zero extra dependencies — JSON5 changes the token grammar
  itself (identifier keys, single quotes, hex integers, line continuations),
  so the JSONC comment-stripping approach cannot apply. Where the mapping
  spec is stricter than JSON5 the spec wins: hex and decimal integers must
  fit in `i64` (F0.5), `Infinity`/`NaN` in every spelling are errors (F0.6),
  an unpaired `\uXXXX` surrogate is an error and a valid pair combines
  (F3.5), and duplicate keys follow HOCON semantics — objects merge,
  otherwise last-wins (F0.7). Nesting is capped at the core parser's 128
  levels (rs-specific: a stack overflow aborts the process). Lands in
  lockstep with go.hocon#193 and the ts.hocon / py.hocon ports.
- `Config::render_hocon()` — HOCON emitter (xx.hocon E18): renders a resolved,
  data-only `Config` as HOCON text. The contract is the round trip —
  `parse(render(tree))` yields the same value tree — with the byte format
  deliberately unpinned. Root fields braceless, nested objects as `key { … }`,
  newline-separated arrays, two-space indent; keys and strings emit bare only
  when provably unambiguous (`"8080"`, keywords, and `${…}` look-alikes stay
  quoted), multi-line strings triple-quote only when lossless. An unresolved
  placeholder is a `ConfigError`. Lockstep port of go.hocon v1.11.0
  `RenderHOCON`, landing with the ts.hocon / py.hocon ports; validated against
  the shared round-trip corpus rt01–rt10 (`make testdata` syncs
  `tests/testdata/emitter-roundtrip/`).
- `hocon::from_str::<T>()` and `hocon::from_file::<T>()` (`serde` feature) —
  one-step parse + deserialize into any `serde::Deserialize` type, the
  `serde_json::from_str` shape. Substitutions resolve against the process
  environment exactly like `parse` / `parse_file`; a deserialization failure
  surfaces as `HoconError::Config` with an empty `path` (the document root),
  matching the array-root convention. The existing composition points
  (`Config::deserialize`, `Config::get_as`, `serde::from_value`) are unchanged.

## [1.12.0] - 2026-07-31

Cross-impl release, coordinated to land at v1.12.0 across go.hocon / ts.hocon /
rs.hocon / py.hocon so the ecosystem stays on one version line.

**Minor, not patch, and one change is BREAKING in both directions**: the `.env`
adapter now runs the prefix filter before validation (a file that used to fail
may now load) and refuses a variable name containing whitespace or `#` (a file
that used to load may now fail). Both follow from a spec amendment made after a
cross-check found all four implementations behaving identically *by accident*
— see [xx.hocon#78](https://github.com/o3co/xx.hocon/issues/78).

The rest: deeply nested input returned an error instead of aborting the process
(a Rust stack overflow is `SIGABRT` and cannot be caught, so this one is a cap
rather than a converted error), control characters no longer reach error
messages raw, coinciding sibling YAML keys are an error rather than last-wins,
and the JSONC strip passes stopped allocating a `Vec<char>`.

The F-item spec these errors cite is now public at
[`xx.hocon/docs/format-ingestion-mapping.md`](https://github.com/o3co/xx.hocon/blob/main/docs/format-ingestion-mapping.md);
it previously lived in a private working scope.

The published version comes from the tag (`cargo set-version` in the release
workflow); `Cargo.toml` carries a snapshot version and is not bumped here.

### Changed — `.env`: the prefix filter runs first, and names are validated (F1.7)

**BREAKING both ways**: a line the prefix discards is no longer validated (so a
`.env` that used to fail may now load), and a name containing whitespace or `#`
is now refused (so one that used to load may now fail).

Three things, all pinned by an amended spec F1.7 after cross-checking found all
four implementations behaving identically by accident
([xx.hocon#78](https://github.com/o3co/xx.hocon/issues/78)):

- **The prefix filter moves ahead of validation.** The value was parsed before
  the filter and the path mapped after it, so one check landed on each side —
  `BAD=x # y` failed even when the caller only wanted `APP_*`, while
  `OTHER__=x` was never checked at all. `load`'s contract already said which
  way this goes ("entries outside the prefix are never inspected", the F1.1
  principle); the two functions disagreeing was the actual inconsistency.
- **`export` may be followed by spaces or tabs.** Matching the literal
  `export ` missed a tab, so `export<TAB>FOO=bar` became the variable
  `export<TAB>foo` — a key nothing would ever look up, produced silently. Space
  and tab specifically, matching what this dialect already trims on the value
  side; anything else leaves `export` part of the name, where the rule below
  refuses it. A name that merely begins with `export` is still a name.
- **A name containing whitespace or `#` is an error.** F1.7's rule for values —
  an error naming the fix rather than a guess about the author's intent —
  applies to names too; both characters mean the line was mis-parsed.
  `FOO BAR=baz` and `FOO#x=1` used to become the keys `foo bar` and `foo#x`.
  Deliberately narrower than a POSIX name grammar, which would reject
  `APP_FOO.BAR` — a name F1.2 documents as valid.

### Fixed — `adapters::env`: control characters went into error messages raw

`display_path` escaped only `\` and `"`, so a variable name holding a newline or
a NUL put it straight into the collision message — the one place the escaping
exists to prevent, since such a name can break the line a reader sees in a log.
go.hocon and py.hocon spelled the same segment two other ways again
([xx.hocon#76](https://github.com/o3co/xx.hocon/issues/76)).

A quoted segment is a JSON string literal now — which is also HOCON's own
quoted-string syntax — pinned as spec F0.10, so all three produce the same text
for the same key. **U+2028 / U+2029 are escaped** although JSON permits them
raw, for the same log-safety reason. Printable non-ASCII stays itself (`é`,
`İ`), because F1.3 leaves such segments unfolded and escaping them would bury
the common case.

The bare-segment rule now admits `A`–`Z` as well, matching go.hocon: HOCON's own
grammar accepts an uppercase key unquoted, and the adapters that do not
case-fold share this renderer.

The rendered path is **not** guaranteed to paste into a getter — measured, no
implementation's path parser decodes escapes inside a quoted segment. What it
does guarantee, and what a collision message needs, is that two different paths
never render alike.

### Fixed — deeply nested input aborted the process instead of returning an error

**BREAKING** (a document nested deeper than 128 levels is now refused).

`hocon::parse` on a document nested past what the stack holds overflowed and the
**process aborted** — not a `Result::Err` a caller can handle, and not a panic
`catch_unwind` sees ([#162](https://github.com/o3co/rs.hocon/issues/162)). On a
release build it took 15 kB of input on the main thread, and less on a spawned
one: Rust gives a spawned thread 2 MiB, where this parser survived ~600 levels
and aborted by 1000. A library called from a request handler gets that stack,
not the main thread's 8 MiB.

Object and array nesting is now capped at **128 levels**, in `parse` and in
`from_map` (which takes a tree the caller built, and recursed past the stack for
the same reason). Over the limit is a `ParseError` / `ConfigError`.

A `.properties` dotted key is capped at **64 segments**, the limit the env
adapter already had and the one ts.hocon, py.hocon and go.hocon use: one key
builds the same unbounded chain one variable name does, through a `set_nested`
that recurses per segment.

The sibling implementations do not cap this — they catch their runtime's own
recursion error and rethrow it as their own type, which needs no number. Rust
has no equivalent, so the limit has to come *before* the overflow. The number is
measured rather than picked: `serde_json` refuses at 128 (admitting 127, one
level fewer than the core, which counts the levels it enters), so this crate's own
`adapters::jsonc` has been rejecting documents deeper than 127 since it shipped,
and JSON is a subset of HOCON — a document the core accepted but the crate's own
JSONC adapter refused would mean one crate enforcing two limits. Every fixture
in the shared xx.hocon corpus is at most 8 levels deep apart from one
adversarial file harvested to probe exactly this.

Capping the parse also bounds the tree, which matters twice over: the resolver's
walk and `HoconValue`'s own `Drop` are both recursive, so an uncapped depth could
abort during teardown even after a successful parse.

Not covered, because it is not this crate's to reach: a `serde_json::Value` the
caller builds thousands of levels deep overflows in *serde_json's* recursive
`Drop` when it goes out of scope, whatever `from_map` returns.

### Fixed — `adapters::yaml`: coinciding sibling keys were last-wins, not an error

**BREAKING** (input previously accepted is now refused; rename one of the two
keys — quoting only helps where it changes the key text, as `0x10` → `"0x10"`
does and `1` → `"1"` does not).

`yaml::parse("1: a\n'1': b\n")` produced a config holding only `"1" = "b"`. The
integer key and the string key are distinct in the decoded `Yaml::Hash` but
`key_string` maps both to `"1"`, so writing the second dropped the first's value
with nothing to show for it — the silent loss F5.3 exists to prevent. The same
held for `1.0`/`"1.0"`, `~`/`"null"`, `true`/`"true"` and `0x10`/`"16"`, at any
nesting depth ([#160](https://github.com/o3co/rs.hocon/issues/160)).

The collision is now an error naming both source keys and the path. Merge keys
stay exempt: `<<: *defaults` bringing in a key the mapping then overrides is
YAML's own semantics.

Which forms coincide follows from `yaml-rust2`'s scalar resolution and is not
aligned across implementations (F5.1) — `1.0` gives `"1.0"` here and in
py.hocon, `"1"` in go.hocon and ts.hocon. What is common is that a coincidence
errors.

### Fixed — documentation that had drifted away from the code

Nothing was checking the README's factual claims, so they aged with each
release. The ones that can be recomputed from a source of truth in this
repository are now pinned by `tests/docs.rs`, which runs in the publish
workflow — a stale README fails the cut.

- **"Stricter than Lightbend — S8.6 leading-hyphen rejection" described behavior
  retracted in v1.3.0.** `a = -foo`, `a = -`, and (since v1.9.0) `a.-foo = 1`
  all parse; the section told readers to quote values that need no quoting. The
  E8 amendment and its retraction are already recorded in the [1.3.0] and
  [1.9.0] sections, so the section is removed rather than rewritten.
- **The compliance rates were a 2026-05-13 snapshot** (75.6% / 84.0%) against
  the current 92.9% / 100.0%. They are now recomputed from the status glyphs in
  `docs/spec-compliance.md` and compared against the table, so the two cannot
  diverge again. The MSRV the README states is likewise checked against
  `Cargo.toml`.

### Fixed — the F-item spec citations pointed at a document readers cannot open

The `adapters` module doc and the fixture manifest cited
`docs/specs/format-ingestion-mapping.md`, which is not in this repository — it
lived in a private working scope. The adapters raise errors that name items from
it (`(spec F0.5)`, `(spec F1.6)`), so anyone following a citation reached
nothing. The spec is now published at
[`xx.hocon/docs/format-ingestion-mapping.md`](https://github.com/o3co/xx.hocon/blob/main/docs/format-ingestion-mapping.md) and every citation points
there ([xx.hocon#81](https://github.com/o3co/xx.hocon/issues/81)). Error text is
unchanged; only the pointers move.

### Changed — `adapters/jsonc`: the strip passes no longer allocate a `Vec<char>` ([#155](https://github.com/o3co/rs.hocon/issues/155))

`strip_comments` and `strip_trailing_commas` each collected the whole document
into a `Vec<char>` — four bytes per character on top of the text it came from —
so a large `.jsonc` peaked at several times its own size. Both now walk the
`&str` with `char_indices()` and slice it directly.

Measured on a 1 MiB document, peak allocation above the input:

| | peak |
|---|---|
| `Vec<char>` | 5.6x |
| `char_indices` | 3.45x |

The remainder is `serde_json`'s `Value` and the `Config` tree, which this does
not touch.

**The safety property is preserved by the same argument, not weakened.** The
`Vec<char>` was there because indexing chars makes a non-char-boundary slice
structurally impossible, and a byte-level rewrite would have given that up.
Offsets from `char_indices()` are char boundaries *by provenance* — each is
either an index the iterator yielded or that index plus the exact `len_utf8` of
the character there, never computed arithmetic — so `&src[i..j]` still cannot
panic.

The adversarial corpus that established the original property is now committed
(52 inputs across the eight categories the issue names) and runs on every build,
along with a peak-allocation guard that fails if a `Vec<char>` reappears. No
behaviour change: `parse` accepts and refuses exactly what it did.

## [1.11.0] - 2026-07-26

### Fixed

- **A single-line `/* */` comment in a JSONC document no longer splices its
  neighbors into one token** (`adapters::jsonc`). The comment stripper replaced
  a block comment with only the newlines it contained, so a comment without any
  became the empty string: `{"a": 1/*x*/2}` quietly parsed as `12` and
  `tr/*x*/ue` as `true`. A comment now leaves at least one space behind (spec
  F3.2), so both are the syntax errors they always should have been. A lone
  `\r` now also terminates a `//` comment, so the first `//` in a CR-delimited
  file no longer swallows the rest of the document, and every line terminator
  inside a stripped block comment survives verbatim — previously a `\r\n` pair
  collapsed to `\n` and a lone `\r` was dropped, drifting the line numbers a
  decoder reports for anything after the comment.
- **A literal `.` in an environment variable name no longer becomes a path
  boundary** (`adapters::env`). The mapped path was joined on `.` and re-split,
  so `APP_FOO.BAR=v` nested into `foo` → `bar` and falsely collided with
  `APP_FOO__BAR` under F1.6. Paths are now carried as segment lists end-to-end
  (amended spec F1.2): `APP_FOO.BAR` yields the single quoted-addressable
  top-level key `"foo.bar"` and coexists with `APP_FOO__BAR`; only `__` creates
  hierarchy. Applies to `load`, `load_from` and `parse_dotenv` alike; a genuine
  post-mapping collision is still an error.

  **Migration**: if you used a `.` in a variable name to build hierarchy, that
  now produces a single flat key rather than a nested one, and does so *without
  an error*. `APP_FOO.BAR=v` was reachable as `foo.bar` and is now reachable
  only as `"foo.bar"`. Use `__` for hierarchy: `APP_FOO__BAR=v`.
- **A non-UTF-8 environment entry no longer aborts the program.**
  `std::env::vars()` panics while iterating if *any* entry's name or value is
  not valid UTF-8, so every entry point that inherits the process environment
  — `parse`, `parse_file`, `Parser::parse`, `Parser::parse_file`,
  `Config::resolve` / `resolve_with` with `use_system_environment`, and
  `adapters::env::load` — panicked on an entry the config never mentions. The
  environment is now read through `vars_os` in one place (spec F1.9), and what
  happens to an undecodable entry depends on whether the caller asked for it:

  - **Substitution** (`${VAR}` / `${?VAR}`) treats it as absent — `${?VAR}`
    falls through to its default, `${VAR}` raises the ordinary unresolved
    error, and neither ever yields lossily-converted text (F1.9a).
  - **`adapters::env::load`** *errors* if an entry matching the mount prefix is
    undecodable (F1.9b). A bulk mount asks for a whole namespace, so omitting a
    key would return a subtree that looks complete while an operator's setting
    is missing and a stale default silently wins. Entries outside the prefix
    are ignored regardless, so an unrelated undecodable variable can never fail
    a mount.

  No working configuration changes meaning: the previous behaviour for anyone
  affected was a crash, not a successful parse.
- **A very long environment variable name or `.env` line no longer aborts the
  process** (`adapters::env`). Path nesting recurses per segment, and the
  resulting tree drops recursively, so a name with enough `__` separators
  overflowed the stack — an abort, which no `catch_unwind` can contain. Linux
  permits a 128 KiB environment entry and `parse_dotenv` accepts arbitrary file
  text, so this was reachable from input. Paths deeper than 64 segments are now
  an error.
- **A leading UTF-8 BOM is stripped by every adapter** (spec F0.9). The YAML,
  `.properties` and `.env` adapters admitted it into the first key, so a
  BOM-prefixed file written by a Windows editor parsed successfully while a
  lookup of `a` missed the key `"\u{feff}a"` — the value was silently
  unreachable. JSONC previously failed outright and now parses. The core HOCON
  parser already ignored it.
- **Environment key lowercasing is ASCII-only** (spec F1.3). Rust's full
  Unicode `to_lowercase` maps `İ` (U+0130) to `i` + U+0307 while Go's simple
  mapping yields plain `i`, which decides whether `APP_İ` collides with `APP_I`
  under F1.6. The mapping is now pinned rather than inherited from the stdlib,
  so the four implementations agree.
- **The F1.6 collision message is a valid path expression.** It wrapped an
  already-quoted rendering in a second pair of quotes, producing the
  unparseable `both map to "a."foo.bar""`. Segments are now quoted once, only
  when needed, with `\` and `"` escaped — `both map to a."foo.bar"` — matching
  py.hocon so the implementations report collisions identically.
- **CI now runs the adapter test suites.** `tests/adapters_test.rs` and
  `tests/format_ingestion_test.rs` are `#![cfg(feature = "adapters")]`, and
  every CI command ran only the default and `serde` feature sets — so both
  compiled to *empty* test binaries and reported success without asserting
  anything. That is how the adapter defects above reached a release.
  `--all-features` runs were added to the test, publish and lint workflows and
  to `make test`, and the coverage job now measures the adapter modules instead
  of reporting them as uncovered.

### Changed

- **`toml` is capped to its 1.0 line** so the declared MSRV of **1.82** holds
  for every feature combination. toml 1.1 raised its MSRV to 1.85, which would
  have made `rust-version` untrue for `adapters-toml` alone — a split Cargo
  cannot express, leaving a 1.82 user with an `edition2024` manifest error
  instead of a rust-version diagnostic. The MSRV CI job now runs
  `cargo test --all-features`, so this is verified on every push rather than
  documented and hoped for.
- **docs.rs now renders the adapter modules.** Without
  `[package.metadata.docs.rs] all-features = true` the feature-gated `adapters`
  module documented as empty, hiding all of its API documentation.

## [1.10.0] - 2026-07-25

### Added — format adapters for config owned by other programs

- **Properties, env, JSONC, TOML and YAML can now be mounted under a HOCON
  document**, so a `${...}` can reach into a file another program maintains
  (`hocon::adapters::{properties,env,jsonc,toml,yaml}`). Each is behind a cargo
  feature (`adapters-properties`, `adapters-env`, `adapters-jsonc`,
  `adapters-toml`, `adapters-yaml`; `adapters` enables all five), so the default
  build still resolves to `indexmap` alone. `properties` and `env` add no
  dependency; `jsonc` uses `serde_json`, `toml` the `toml` crate, `yaml`
  `yaml-rust2`. Plain JSON needs no adapter, HOCON being a JSON superset.
- Ingestion is AST-level — a document is decoded and built into a value tree,
  never rendered to HOCON text. A `${a.b}` in a mounted value stays literal.
  Parse the host document with `resolve_substitutions = false` before attaching
  the fallback.
- **YAML scalar resolution is the library's answer, not a guarantee here**, so
  `yaml::from_value` takes an already-decoded tree for a caller who needs a
  different library or schema. `yaml-rust2` is the packaged default; because it
  leaves merge keys unresolved, `<<` merging is implemented in the adapter — a
  `<<` surviving as a field is a structural difference, which the spec does own
  (F5.2), unlike scalar resolution.

### Fixed — `.properties` now accepts the whole java.util.Properties syntax (S23.5, S23.6)

- **Backslash continuations, escapes, and whitespace separators in a
  `.properties` file were mishandled**, and a continued line was dropped
  silently. `parse_properties` had implemented roughly the
  `key=value`-with-comments subset; `b\:c = 2` produced the key `b\` with value
  `c = 2`, and `a = one\` continued by `two` lost the second line. S23.5/S23.6
  were out-of-scope until [xx.hocon#73](https://github.com/o3co/xx.hocon/pull/73)
  brought them in.
- **Behavior change**: a `.properties` value keeps its trailing whitespace (Java
  skips whitespace before a value, never after it). Internally `parse_properties`
  and `properties_to_hocon` now return `Result` so a malformed escape is
  reportable — the module is `pub(crate)`, so this is **not** a public-API break.
  A Rust `String` cannot hold an unpaired surrogate, so that is an error rather
  than a silent replacement character; ts.hocon accepts one, its strings being
  UTF-16 like Java's (S1.2.6). The syntax layer is shared with
  `adapters::properties`.

### Fixed — empty path segments in key position rejected (S11.7, [xx.hocon#68](https://github.com/o3co/xx.hocon/issues/68))

- **`a..b: 3`, `.a: 3`, `a...c: 4` and `a...c."": 4` are now parse errors instead of
  silently collapsing to `{"a":{"b":3}}` / `{"a":3}` / `{"a":{"c":4}}`.** HOCON.md
  L515-519 is explicit: an empty path element must always be quoted, so `a."".b` is a
  valid three-element path while `a..b` — and any path starting or ending with `.` —
  "is invalid and should generate an error". `parse_key` (src/parser.rs) split the
  unquoted key token on `.` and *filtered out* the empty pieces, so adjacent and
  leading dots vanished without trace. It now rejects an empty piece unless it is a
  legitimate leading separator continuing an existing path (`"b.c".d` lexes as `.d`;
  E13's `a .b` / `a. .b` likewise) or the trailing piece already governed by the
  existing `trailing_dot` guard. The substitution-path lexer (`parse_subst_body`)
  already enforced this rule — the two sites stay separate because that one validates
  a char stream while key paths arrive as tokens with the dots embedded in the text.
  Quoted empty elements (`a."".b: 3` → `{"a":{"":{"b":3}}}`, S11.6), trailing-dot
  rejection, and the E13 path-whitespace forms are all unchanged. Pinned by
  `tests/issue68_path_empty_segment.rs` (xx.hocon `path-empty-segment/pe01–pe08`).

### Fixed — backtick rejected in unquoted strings (S8.1, [xx.hocon#68](https://github.com/o3co/xx.hocon/issues/68))

- **`` a = `t` ``, `` `k` = 1 `` and `` a = x`y `` are now parse errors instead of
  parsing as an unquoted string / key.** HOCON.md L245-247 lists the forbidden
  characters for unquoted strings as ``$ " { } [ ] : = , + # ` ^ ? ! @ * & \``;
  backtick was the only member missing from `is_unquoted_start` and
  `is_unquoted_continue` (src/lexer.rs), so it leaked into unquoted runs while every
  other member was rejected. Backtick inside a quoted string remains ordinary content
  (`a = "x\`y"` → `{"a":"x\`y"}`). `(` and `)` are deliberately NOT in the forbidden
  set ([xx.hocon#34](https://github.com/o3co/xx.hocon/issues/34)) and are untouched.
  Pinned by `tests/issue68_path_empty_segment.rs` (xx.hocon
  `unquoted-forbidden/uf01–uf04`).

### Fixed — `include file()` no longer swallows same-line sibling fields ([#149](https://github.com/o3co/rs.hocon/issues/149))

- **`aa = {include file("x.conf"), b = "ww"}` now keeps `b`.** After the quoted
  path of a `file()` include, the parser skipped everything up to the end of
  the line instead of consuming just the closing `)`, so any `, field = value`
  following the include inside an object literal was silently dropped —
  regardless of whether the included file existed. The parser now consumes
  only the closing-paren token(s) — spaced forms like
  `required( file( "x" ) )` lex as consecutive `)` tokens and are consumed
  too, while a fused `)junk` token is not treated as a closing paren.
  Behaviour note: junk after the include path (spaced or fused with the
  paren) was previously skipped silently; it now surfaces as a parse error,
  and a `file()` include with no closing `)` at all is now a parse error as
  well.
  Found by the harvested ecosystem corpus
  ([xx.hocon#66](https://github.com/o3co/xx.hocon/pull/66),
  `mikai233-hocon-rs/demo.conf`). Pinned by
  `tests/issue149_include_file_trailing_fields.rs`.

## [1.9.0] - 2026-07-23

Cross-impl release coordinated to land at v1.9.0 across ts.hocon / go.hocon / rs.hocon / py.hocon. Covers the two same-day spec corrections from [xx.hocon#62](https://github.com/o3co/xx.hocon/pull/62) (S3.1 — empty document parses to `{}`) and [xx.hocon#64](https://github.com/o3co/xx.hocon/pull/64) (S3.5 — array-root document rejected with a type error), plus the S19.8 case-sensitive duration units breaking change (queued since the previous cycle, shipped here). MINOR (not PATCH): rs adds public API surface (the `HoconError::Config(ConfigError)` variant — additive, `HoconError` is `#[non_exhaustive]`), and the error-taxonomy / empty-document behavior changes are consumer-observable. `Cargo.toml` bumped to 1.9.0 in this release-prep (the publish workflow's `if TAG_VERSION != CURRENT` guard makes this idempotent).

### Fixed — array-root document rejected with a type error (S3.5, [xx.hocon#64](https://github.com/o3co/xx.hocon/pull/64))

- **`parse("[1,2]")` now returns the new `HoconError::Config(ConfigError)` variant
  ("document has type array rather than object at file root", HOCON.md L989-991, with
  origin + bracket position) instead of `HoconError::Parse` "expected key".** An
  array-root document is syntactically valid HOCON; the reference implementation
  parses it and rejects at the Config boundary (`Parseable.forceParsedToObject`,
  `ConfigException.WrongType`). `parse_tokens` now parses the root array (malformed
  arrays and trailing content remain `ParseError`s); all four parse entry points
  reject via `reject_array_root`. Include paths (file + package) raise
  `HoconError::Resolve` "included file has array at file root … (HOCON.md L993-994)"
  naming the **innermost** included source (the AST is checked at each parse site, so
  nested chains cannot accuse an intermediate file). `ConfigError`'s `Display` omits
  the path clause when `path` is empty (file-root errors have no access path).
  **API note**: `HoconError` gains a `Config(ConfigError)` variant — non-breaking
  (`HoconError` is `#[non_exhaustive]`). Net behavior is unchanged (array-root
  documents still error) — only the error class, layer, and message change. Pinned by
  `tests/spec_s3_5_array_root.rs` (xx.hocon `array-root/ar01–ar03` `.error` sidecars).

### Fixed — empty document parses to `{}` (S3.1 corrected, [xx.hocon#62](https://github.com/o3co/xx.hocon/pull/62))

- **`parse("")` (and whitespace-only / comment-only / BOM-only input) returns an empty
  `Config` instead of erroring.** The S3.1 checklist item "Empty file is invalid
  (HOCON.md L130)" misread the L130-132 *JSON baseline* as HOCON-normative; the
  L134-136 brace-omission relaxation parses any document not beginning with `[` or `{`
  as if enclosed in `{}` — an empty document is therefore the empty object. Confirmed
  by the reference implementation (Lightbend's `"Empty document"` error is
  `ConfigSyntax.JSON`-only; `ConfigFactory.parseString("")` is a valid empty config in
  its own test suite). The Phase 6 #3h `assert_non_empty_document` guard (a
  regression) is removed from all four parse entry points (`parse_with_options`,
  `parse_string_with_options`, `parse_file_with_env`, `parse_with_env`), and the
  file-include #105 carve-out in `include_loader.rs` is gone — `parse_tokens` yields
  an empty object AST naturally, so the rule is uniform across top-level, file
  includes, and E11 package includes (which never carried the guard; whitespace/
  comment-only registered content is now pinned for cross-impl parity). Pure
  loosening — no previously-valid input changes meaning; previously-rejected empty
  documents now succeed. Pinned by `tests/spec_s3_1_empty_file.rs`,
  `tests/conformance_empty_file.rs` (ef01–ef06 `{}` sidecars now normative),
  `tests/issue105_empty_include.rs`, and `tests/include_package_test.rs`.

### Changed — **BREAKING**: duration unit names are case-sensitive (S19.8, HOCON.md L1304)

- **`get_duration` (and `get_duration_option`) now reject non-lowercase duration units** per HOCON.md L1304 ("The
  supported unit strings for duration are case sensitive and must be lowercase").
  Previously `parse_duration` lowercased the unit before matching, so `"100 MS"`,
  `"100 Seconds"` etc. were wrongly accepted; they now return `Err`. Lowercase units
  are unaffected. This also makes `get_duration` consistent with `get_period`, whose
  unit match was already case-sensitive under the same spec rule. Aligns with
  go.hocon (already compliant) and ts.hocon's equivalent fix in the same cross-impl
  cycle. Flips the S19.8 compliance cell ❌ → ✅.

## [1.8.0] - 2026-06-16

### Added — deserialize any node + `HoconValue` accessors

Closes the "value → type for any node" gap: previously only the whole config root
(`Config::deserialize`) or object subtrees (`get_config().deserialize()`) could be
deserialized, and a borrowed `HoconValue` had no typed accessors. All additive.

- `hocon::from_value::<T>(&HoconValue)` — deserialize an arbitrary value fragment
  (object, array, or scalar) into `T`. Mirrors `serde_json::from_value` (borrowing).
  Requires the `serde` feature.
- `HoconDeserializer` and `HoconDeserializer::new` are now `pub` (reachable as
  `hocon::serde::HoconDeserializer`) so the deserializer can be used at serde
  composition points (`DeserializeSeed`, `#[serde(deserialize_with = ...)]`).
- `Config::get_as::<T>(path)` — deserialize the node at `path` into `T`, accepting
  any node (e.g. `get_as::<Vec<_>>("servers")`), not just objects. Errors map to
  `ConfigError` consistently with the other getters (`is_not_resolved()` preserved).
- `HoconValue` accessors: `as_str` (strict — string scalars only), `as_i64`,
  `as_f64`, `as_bool` (HOCON-aware coercion), `as_object`, `as_array` (structural —
  a numeric-keyed object is not coerced; use `get_as`/`from_value` for that), and
  `is_object` / `is_array` / `is_scalar` / `is_null`.

### Changed

- Integer deserialization (serde `Config::deserialize` / `get_as` / `from_value`)
  now coerces **quoted** whole-number float/exponent strings (e.g. `"1e3"`, `"1.0"`)
  to integers, matching `Config::get_i64`. Previously this truncation applied only
  to unquoted `Number`-typed scalars, so `get_i64` and the serde path disagreed on
  quoted numeric strings; they are now consistent.

### Fixed — integer coercion precision hole for float-like literals ≥ 2^52 ([xx.hocon#56](https://github.com/o3co/xx.hocon/issues/56))

- **Float-like integer coercion now derives wholeness and the integer value from
  the raw decimal text instead of an intermediate `f64`**, across all three i64
  coercion surfaces (`Config::get_i64`, `HoconValue::as_i64`, serde `get_as::<i64>`
  / `from_value`). The previous `f64::fract() == 0.0` check was unsound at high
  magnitudes: above 2^52 an `f64` cannot represent fractional parts, so a non-whole
  literal like `9007199254740992.5` rounded to a whole `f64` and was wrongly
  accepted, and a would-be-whole literal like `9007199254740993.0` rounded to the
  wrong integer (silent off-by-one). The text-based check rejects genuinely
  non-whole values at any magnitude and yields the exact integer for whole ones,
  while still accepting large whole literals such as `1e16`. The triplicated f64
  fallback is replaced by a single shared `whole_float_to_i64` helper. ts.hocon is
  unaffected (no integer coercion: `number` is float64, int-ness is a zod concern).
  Pinned by `tests/issue56_i64_coercion_precision.rs`.

## [1.7.1] - 2026-06-14

Cross-impl coordinated patch release (v1.7.1 across go.hocon / ts.hocon / rs.hocon). The substantive change is in rs.hocon: a false-positive `circular substitution` fix from a cross-impl audit of the cycle-recovery path ([#135](https://github.com/o3co/rs.hocon/issues/135) / [#136](https://github.com/o3co/rs.hocon/pull/136)); go.hocon already resolved the same shapes at v1.7.0 (its #135 defer-substitution work) and ts.hocon was unaffected, so their v1.7.1 carries no functional change and exists for cross-impl version parity. Also includes a CI testdata-cache fix ([#137](https://github.com/o3co/rs.hocon/pull/137)). No public API changes; safe drop-in upgrade from v1.7.0.

### Fixed — false-positive `circular substitution` from cycle-recovery on chained self-refs nested below an outer-merge boundary

Two related defects in the cycle-recovery path:

1. **`utils::deep_merge_res_obj_into`** does not fold deeply-nested
   self-refs inside the value it stores as an outer-level prior.
   `fold_or_skip_prior` only matches `Subst` nodes whose path equals
   the outer key, so a `Subst("<outer-key>.x.y.z")` nested inside
   `prior` passes through unfolded — silently breaking the
   "every saved prior is self-ref-free" invariant from
   `fold_self_ref.rs`'s module comment. A later cycle-recovery descent
   into the saved prior trips `contains_subst_by_path` on a
   self-reference the leaf-level path already has a folded value for,
   the `xx.hocon#27 sr12` short-circuit fires, and the resolver errors
   `circular substitution` even though the leaf has a resolvable
   prior chain. Fixed by adding a `fold_nested_self_refs` pass after
   `fold_or_skip_prior` in `deep_merge_res_obj_into`'s Obj-Obj branch.

2. **`substitution_resolver::resolve_subst`'s cycle-recovery call**
   resolved `&prior` (the whole outer prior, often the entire
   root-segment subtree) instead of `prior_for_check` (the value
   already descended along `s.segments[1..]`). For multi-segment
   substitutions this returned the wrong subtree — typically an
   `Object` where the substitution targeted a leaf — which then
   surfaced as a downstream `S10` kind-mismatch in any concat that
   consumed the result. The defect was masked by (1) — most
   multi-segment cycle paths bailed out via `skip_due_to_self_ref`
   before the broken resolution call.

`pyhocon`, Lightbend's reference impl, and `mockersf/hocon` all
parse the same shapes correctly. No public API changes; safe drop-in.

### Fixed

- **CI: testdata fixtures are fetched fresh instead of partially cached**
  (follow-up to [#101](https://github.com/o3co/rs.hocon/issues/101)). The
  testdata cache stored only `tests/testdata/expected` + `.xx-hocon-version`,
  not the `tests/testdata/hocon/` `.conf` fixtures. On a warm-cache job
  `make testdata` short-circuited (matching pin) and never downloaded the
  fetched-only `.conf` files, so `cargo test` panicked with `No such file` on
  fixtures like `concat-errors/ce09`, `ce15` — nondeterministically across
  macOS / Windows / coverage depending on which jobs hit a warm vs cold cache.
  Rather than patch the partial cache (caching the whole `hocon/` tree would
  clobber git-tracked fixtures with stale cached copies), the CI cache is
  removed and `make testdata` now fetches the fixtures fresh each run: it
  resolves the xx.hocon SHA once via `git ls-remote` (no REST API rate-limit),
  downloads the archive for that exact SHA (pin always matches content), and
  writes the same SHA to `.xx-hocon-version`, with `set -e` so any failed step
  aborts instead of leaving partial/empty state. No production code touched.

## [1.7.0] - 2026-05-30

Cross-impl release coordinated to land at v1.7.0 across go.hocon / ts.hocon / rs.hocon. The minor bump is driven by [go.hocon#142](https://github.com/o3co/go.hocon/issues/142) (additive `GetXxxE` accessor family in go.hocon — rs.hocon's `Result`-primary API was the prior art that inspired the go-side addition). **No functional changes in rs.hocon**: this release exists to keep cross-impl version parity per project convention (precedent: v1.6.0's coordinated minor sync). No public API changes; safe drop-in upgrade from v1.6.1. `Cargo.toml` is pre-bumped to `1.7.0` (the publish workflow's version-set step is idempotent).

## [1.6.1] - 2026-05-29

Bugfix release: S13b.2 `+=` accumulation across includes ([go.hocon#134](https://github.com/o3co/go.hocon/issues/134)) — the follow-up deferred from v1.6.0. No public API changes; safe drop-in upgrade from v1.6.0. `Cargo.toml` is pre-bumped to `1.6.1` (the publish workflow's version-set step is idempotent).

### Fixed — S13b.2 `+=` accumulation across includes ([go.hocon#134](https://github.com/o3co/go.hocon/issues/134))

- **Repeated `+=` array appends across included files now accumulate in document order**, matching Lightbend's treat-includes-as-textual-inlining semantics (HOCON.md L732, `a += b` ≡ `a = ${?a} [b]`). `include "first" (items += "a"); include "second" (items += "b"); items += "main"` now yields `["a", "b", "main"]` instead of dropping earlier includes' elements. `+=` was an eager-snapshot `AppendPlaceholder` whose `existing` was captured in each included file's isolated scope, so the cross-include merge overwrote it. The fix desugars `+=` to the `${?key} [elem]` concat at structure-build time so it flows through the chained-self-ref machinery (#118/#119/#120), and `deep_merge_res_obj_into` now splices the destination's pre-merge value into the included chain's `known_absent` bottom (`fold_known_absent_self_ref`). Reset semantics (an explicit `k = [...]` before a `+=`, in either an included file or the parent) are preserved via a new `ResObj.reset_keys` origin flag — distinguishing a *reset* from a *within-file `+=` chain* (which also records a prior, and which the naive "src has a prior" discriminator wrongly conflated with reset). The eager `AppendPlaceholder` variant and `resolve_append` are removed. The same fold discipline is applied in `merge_unresolved` (the E12 `with_fallback` path) so a deferred `with_fallback` whose fallback uses `+=` accumulates correctly (`parse_string_with_options("items += \"r\"", deferred).with_fallback(parse_string_with_options("items += \"f\"", deferred)).resolve(...)` → `["f","r"]`) instead of dropping the fallback's element. Pinned by 15 tests in `tests/s13b_2_plus_equals_include_accumulation.rs`, including within-file chains inside a later include merged onto a non-empty destination, the deferred `with_fallback` + `+=` case, and the `+= [array]` single-element nesting / degenerate self-ref / allow-unresolved deferral cases.

## [1.6.0] - 2026-05-27

Cross-impl release coordinated to land at v1.6.0 across go.hocon /
ts.hocon / rs.hocon. Minor-version bump (skipping v1.5.3 for rs.hocon)
because of the new public-surface addition to `Parser` (see "Added") and
the two S10 string-concat spec fixes below. Carries the spec-compliance
content already shipped in [go.hocon
v1.5.3](https://github.com/o3co/go.hocon/releases/tag/v1.5.3)
(xx.hocon#22 / #27 / #42, go.hocon#128 pins) plus two cross-impl fixes
from the go.hocon#131–#135 audit that apply to rs.hocon: S10.5 (#132)
and S10.11 (#133). (go.hocon#134 — `+=` accumulation across includes —
also applies to rs.hocon but is deferred to a follow-up: the correct fix
is a resolver-chain change that needs the multi-agent-review treatment
the chained-self-ref machinery already required.) Safe drop-in upgrade
from v1.5.2; the only one-time source-visible change is `Token` becoming
`#[non_exhaustive]` (E13, documented below).

### Added — `Parser::parse_with_options` / `Parser::parse_file_with_options`

- **New `Parser` entry points that accept `ParseOptions`**, mirroring the module-level `parse_string_with_options` / `parse_file_with_options` but threading the per-`Parser` package registry through phase 1. This closes an API gap where the deferred-resolve lifecycle (`ParseOptions::with_resolve_substitutions(false)`) was previously only available via the module-level functions, which do not carry a package registry — so deferred parsing of an `include package("identifier", "file")` source was structurally unreachable. The existing `Parser::parse` / `parse_file` / `parse_with_env` / `parse_file_with_env` are now thin delegates to the new methods (no behavioural change for those callers). Pinned by `tests/issue128_include_env_fallback.rs::issue128_include_package_deferred_env_unset_preserves_prior_default`, parity with the go.hocon `TestIncludePackage_OptionalEnvFallback_DeferredPath_PreservesPriorDefault` regression.

### Fixed — S10.5 inner whitespace in value concatenation ([go.hocon#132](https://github.com/o3co/go.hocon/issues/132))

- **Literal whitespace runs between simple values in a string concatenation are now preserved verbatim** (HOCON.md §String value concatenation L332). `parse_value` inserted a single hardcoded `" "` separator between concat pieces, collapsing every multi-space run to one space (`foo   bar` → `"foo bar"`, and `"left"  ${?UNSET}  "right"` → `"left  right"` instead of Lightbend's `"left    right"`). The fix threads `peek_preceding_whitespace()` (the lexer field E13 already added for key-position whitespace) into the value-position separator. Single-space concatenations are unchanged, so no existing behaviour shifts. Pinned by 6 tests in `tests/s10_5_concat_whitespace.rs`.

### Fixed — S10.11 numeric lexeme preserved for stringification ([go.hocon#133](https://github.com/o3co/go.hocon/issues/133))

- **Numbers now stringify "as written in the source file" when used as the target of a substitution inside a string concatenation** (HOCON.md L366). `parse_scalar_value` canonicalized integer lexemes via `n.to_string()` (`05` → `"5"`, `01` → `"1"`), so `version = ${major}.${minor}` with `minor = 05` produced `"26.5"` instead of `"26.05"`. The `Number` scalar now retains the raw source lexeme; the numeric accessors (`get_i64`, serde `ScalarType::Number`) already re-parse `raw`, so the standalone value is unchanged (`01` still reads as 1 and serializes as `1`). This refines the earlier E8/F3 decision that over-canonicalized the `raw` field — the two affected E8 unit tests are updated to assert lexeme preservation plus a semantic-accessor check; the us13 JSON fixture (`{"a":1}`) is unaffected. Pinned by 6 tests in `tests/s10_11_numeric_lexeme.rs`.

### Changed — E13 key-position parsing (xx.hocon [#42](https://github.com/o3co/xx.hocon/issues/42))

- **S8.6 is no longer enforced on key path segments** — `foo -bar = 1`, `foo.-bar = 1`, `-foo bar = 1`, `foo -1bar = 1` etc. now parse verbatim per Lightbend 1.4.3. The HOCON.md L270-276 "begin with `-` requires digit" rule is a value-position lexer-disambiguation rule (governed by E8 in [xx.hocon extra-spec-conventions](https://github.com/o3co/xx.hocon/blob/main/docs/extra-spec-conventions.md)); key-position is governed by path-element parsing rules where Lightbend takes characters verbatim. Pinned by 8 new fixtures (`key-hyphen-position/kh01–kh08`) in xx.hocon main. Pure loosening — no previously-valid input is now rejected.
- **Path-expression whitespace adjacent to dots is preserved verbatim** — `a b. c = 1` → `{"a b":{" c":1}}` (leading space on `" c"` preserved); `a b.\tc = 1` → `{"a b":{"\tc":1}}` (HOCON_WS tab uniformly preserved); `a .b = 1` → `{"a ":{"b":1}}` (trailing space on `"a "` preserved). Per Lightbend's char-by-char path parsing. Pinned by 6 new fixtures (`path-expr-whitespace/pw01–pw05, pw07`) + 1 error fixture (`pw06: a b. = 1` → BadPath). See [xx.hocon E13](https://github.com/o3co/xx.hocon/blob/main/docs/extra-spec-conventions.md#e13).
- **Behavior change — key string normalisation no longer fires for path-WS-adjacent-to-dot inputs**. Inputs like `a .b = X` previously produced path `["a", "b"]`; now produce `["a ", "b"]`. Tab between key tokens is now preserved (was normalised to single ASCII space) — `a\tb = 1` now yields key `["a\tb"]` instead of `["a b"]`. Narrow set of affected inputs.
- **Bundled fix — trailing-dot key paths now consistently reject**. `foo. = 1`, `a.b. = 1`, `a b. = 1`, `a. . = 1`, `"a". = 1`, `"a"."b". = 1`, and `a."b". = 1` now return `ParseError` ("path has a trailing period — empty key segment not allowed"). Pre-E13 these silently parsed to the prefix segments. Aligned with Lightbend BadPath and E13 boundary fixture `pw06`. (The quoted-segment shapes were caught by Claude + Codex multi-agent-review convergence on the initial patch — the standalone-dot branch needed to set `trailing_dot=true` after consuming.) Leading-dot (`.foo = 1`) and double-dot (`a..b = 1`) in key paths are NOT addressed in this PR (pre-existing silent-accept gap, no xx.hocon fixture yet — tracked as a follow-up).
- **Bundled fix — dot-WS-dot in key paths produces a WS segment per Lightbend**. `a. .b = 1` now yields `["a", " ", "b"]` (`{"a":{" ":{"b":1}}}`). Caught by Codex multi-agent-review on the cross-impl ts.hocon PR; applied here for consistency.

#### Implementation

- **Lexer**: `Token.preceding_whitespace: String` field added (the literal whitespace chars consumed since the previous token). `Token.preceding_space: bool` retained for clarity at call sites.
- **Parser `parse_key`**: S8.6-in-key check removed; literal `' '` joiner in space-concat replaced with the token's `preceding_whitespace`; post-trailing-dot iteration captures next token's `preceding_whitespace` as `post_dot_prefix` and prepends to next segment; dot-WS-dot branch promotes the WS to its own segment; post-loop guard rejects trailing-dot-before-separator.
- **`Token` marked `#[non_exhaustive]`** (Copilot review on PR #123) — `Token` is publicly re-exported as `hocon::Token` for the narrow inspection surface that integration tests and diagnostic tooling need. Adding the `preceding_whitespace` field broke struct-literal construction regardless of field visibility (`pub(crate)` already prevented external construction), so the field is now `pub` and the struct is `#[non_exhaustive]`. This is the only one-time source break in this release: any downstream code that constructed `Token` via struct-literal syntax (rather than calling `tokenize()` and pattern-matching) needs to switch to inspect-only usage. The narrow-surface advisory in `lib.rs` already signalled this expectation.

#### Fixed (Copilot review on PR #123)

- **Trailing-dot BadPath error now points at the offending `.`** rather than the unrelated next token (`=` / `{` / EOF). Both the unquoted-ends-with-`.` branch and the standalone-dot branch now capture the dot's own `line` / `col` for use in the post-loop error. Pinned by `tests/integration_test.rs::e13_trailing_dot_error_position_points_at_dot`.
- **`post_dot_prefix.clear()` in the standalone-dot branch's else** — defensive symmetry with the trailing-dot continuation branch above. Not observably exploitable in current grammar but the paired branch already clears, so the asymmetry could leak stale state through a future grammar change.

### Fixed — C3 cluster 3h cross-impl resolver bugs ([xx.hocon#27](https://github.com/o3co/xx.hocon/issues/27) — E14, sr12–sr16)

- **sr15 — universal "drop first concat" cross-impl resolver bug** ([xx.hocon#27](https://github.com/o3co/xx.hocon/issues/27)). Optional self-references with no prior value at save time previously caused `fold_or_skip_prior` to skip the prior-save, so the first concat in chains like `a = ${?a} [...]; a = ${?a} [...]` dropped its element. Fix introduces a `SubstPlaceholder.known_absent` sentinel — optional no-prior self-refs fold to the sentinel rather than skipping the save. The sentinel resolves to undefined in `resolve_subst` and is ignored by pointer-identity self-ref detection. 10 new unit tests for `fold_optional_self_ref_absent` branches (`UnresolvedArray` / `Obj` / fallback).
- **sr12 — stack overflow on self-ref-to-same-key in saved prior**. Cycle handler + `is_self_ref` branch now detect when a saved prior contains a self-ref to the same key being resolved.
- **sr13 — post-fold overwrite regression**. Prior is now saved BEFORE `fold_nested_self_refs`. `should_fold_nested` gate refined across rounds 2 + 3 of multi-agent-review (Obj-Obj-subset-keys / Obj-non-Obj convergence, leaf-prior preferred over outer-nav for multi-segment self-refs).
- **sr14 / sr16 — cache pollution on prior-with-external-ref / order-dependent external-then-self-ref**. `resolve_res_obj` now invalidates the cache before resolving each field, writes the authoritative resolved value after, and recursively caches descendants. Combined with the dotted-key cache-collision fix (`string_segments_to_key` escape for `resolving_field_path` join), the four bugs are fixed under a single shared shape.
- **`SubstPlaceholder` marked `#[non_exhaustive]`** for forward-compat as the `known_absent: bool` field was added. `pub(crate)` already prevented external struct-literal construction; this attribute documents the closed-construction stance for downstream `match` clauses that bind the struct by name.

### Tests — cross-impl regression coverage for [go.hocon#128](https://github.com/o3co/go.hocon/issues/128) + [xx.hocon#22](https://github.com/o3co/xx.hocon/issues/22) E6 ordering

- **Pin include-child `${?ENV}` env-with-default semantics so a future refactor to a multi-pass shape can't silently regress to go.hocon's pre-fix shape** ([go.hocon#128](https://github.com/o3co/go.hocon/issues/128) — fixed in go.hocon v1.5.3 / [go.hocon#129](https://github.com/o3co/go.hocon/pull/129)). 5 tests in `tests/issue128_include_env_fallback.rs`: include "file" env-unset / env-set, include package(...) env-unset / env-set, and a deferred-resolve path env-unset case (the new `Parser::parse_with_options` API surface). Env is injected via `hocon::parse_with_env` (string entry point) and `Parser::parse_with_env` / `Parser::parse_with_options` (package-registry entry points) — no `std::env` mutation, no `Mutex` serialisation, parallel-safe. rs.hocon's single-pass substitution-resolve over a merge-time-populated `prior_values` (via `deep_merge_res_obj_into`) is structurally immune to the go.hocon bug; the tests pin that invariant.
- **Pin E6 cross-source list-suffix env-fallback ordering** ([xx.hocon#22](https://github.com/o3co/xx.hocon/issues/22) C4). rs.hocon's resolver had the correct primary → S14c.2 → listSuffix → scalar-env order pre-cycle; the C4 work landed the `ev12c-include-config-defined-wins` fixture in xx.hocon and ts.hocon ported the fix from rs.hocon. The new `tests/env_var_list_test.rs` ev12c-pin regression test in this release reads the shared fixture so any future drift surfaces as a test failure.

## [1.5.2] - 2026-05-23

Cross-impl chained / value-interior self-referential substitution fix — version aligned with [go.hocon v1.5.2](https://github.com/o3co/go.hocon/releases/tag/v1.5.2) (which covers the same two bug classes: [go.hocon#118](https://github.com/o3co/go.hocon/issues/118) + [go.hocon#120](https://github.com/o3co/go.hocon/issues/120)). No public API changes; safe drop-in upgrade from v1.5.0. (v1.5.1 was skipped to match the go.hocon version where the same fix scope landed.)

### Fixed — chained / value-interior self-referential substitution

- **Chained self-referential append and value-interior self-references no longer crash or produce wrong values** ([#119](https://github.com/o3co/rs.hocon/issues/119); cross-impl with [go.hocon#118](https://github.com/o3co/go.hocon/issues/118) and [go.hocon#120](https://github.com/o3co/go.hocon/issues/120) fixed in go.hocon v1.5.1 / v1.5.2). Patterns: chained `${a}` substitution append (`a = ${a} [...]` × N, direct or via includes); array element / object field-value self-references (`a = [${a}, "x"]` × N, `o = { history = ${o}, v = 2 }`, even at chain length 2); multi-segment chain (`r.x = ${r.x} [...]` × N, including length ≥ 4); nested-object scoped self-references (`r { x = ${r.x} [...] }`); include-merge object form (parent `o = { v = 1 }`, included `o = { history = ${o}, v = 2 }`); nested include-merge under an object (parent `r { s = { v = 1 } }`, included `s = { history = ${s}, v = 2 }`). The fix introduces a new `fold_self_ref` module (`fold_self_ref` / `fold_or_skip_prior` / `fold_nested_self_refs` / `contains_subst_by_path`) covering all five wrapping shapes (`Subst` / `Concat` / `UnresolvedArray` / `Obj`); widens `resolve_subst`'s `is_self_ref` detection from the strict `(Subst|Concat)` outer guard to any value whose interior contains the target substitution; widens the `is_owner` path-equality guard to a prefix-match so a substitution to an ancestor of the current field is also detected as a self-reference; and applies a `fold_nested_self_refs` pre-pass + `fold_or_skip_prior` at `structure_builder::apply_field` and `deep_merge_res_obj_into`'s both-objects branch so the recorded `prior_values` is always self-ref-free across all save sites. `deep_merge_res_obj_into` takes a path-prefix argument so the fold checks the full dotted key — without this, the synthetic-object path used for dotted-form chain (`r.x = ${r.x} [...]`) saved an inner prior with bare key `x` that did not match the full-key `${r.x}` self-ref, breaking induction at chain length 4 (caught by Codex during multi-agent review on this fix; go.hocon's resolver is structurally immune because its setPath writes priorValues keyed by full dotted path directly). Reported by post-release audit of go.hocon v1.5.0 (cgordon-driven cross-impl check).

## [1.5.0] - 2026-05-23

Cross-impl spec-compliance + performance release with [go.hocon v1.5.0](https://github.com/o3co/go.hocon/releases/tag/v1.5.0) and [ts.hocon v1.5.0](https://github.com/o3co/ts.hocon/releases/tag/v1.5.0). One new feature ([#44](https://github.com/o3co/rs.hocon/issues/44), S14c.2 include-relativization fallback), two resolver perf wins ([#23](https://github.com/o3co/rs.hocon/issues/23), [#47](https://github.com/o3co/rs.hocon/issues/47)), three spec-compliance bugfixes ([#66](https://github.com/o3co/rs.hocon/issues/66), [#80](https://github.com/o3co/rs.hocon/issues/80), [#72](https://github.com/o3co/rs.hocon/issues/72)). No public API changes; safe drop-in upgrade from v1.4.1.

### Added — S14c.2 config path fallback for relativized substitutions

- **Substitutions inside included files now fall back to the original (non-relativized) config path when the relativized path misses** ([#44](https://github.com/o3co/rs.hocon/issues/44)). Per the Lightbend reference implementation's "resolve against the fully merged tree" behaviour, an included file's `${y}` reference must see `y` defined at an ancestor scope even after relativization rewrites the substitution to `${prefix.y}`. Previously only env-var fallback honoured the original path; config-path lookup tried only the relativized form, so `${y}` inside an included file mounted at `bar { include "..." }` errored as "could not resolve substitution: ${bar.y}" when `y` only existed at root. The fix in `resolve_subst_inner` adds a `lookup_path(self.root, &s.segments[s.prefix_len..])` fallback after the relativized lookup misses and before env-var fallback — so the relativized path still wins when both exist, and env-vars still take precedence over a non-existent original path. Pinned by 4 new tests in `tests/include_test.rs` (`s14c_2_*`).

### Performance — resolver clone reduction

- **`deep_merge_hocon_objects` no longer clones the existing subtree or the overlay's `new_fields` on each recursive call** ([#23](https://github.com/o3co/rs.hocon/issues/23)). The pre-fix `(merged.get(&k).cloned(), &v)` shape produced O(N²) work for an N-deep nested object merge because every level deep-cloned the subtree below it. The refactor peeks at types by reference (`matches!`), then takes ownership of the existing inner `IndexMap` via `mem::take` and consumes `v` directly — both clones eliminated. Observable behaviour (overlay-wins on scalars/arrays, deep-merge on object/object, IndexMap position preserved on existing-key updates) is unchanged and pinned by 6 new unit tests in `src/resolver/utils.rs`.
- **`SubstitutionResolver::resolve` no longer clones the root `ResObj`** ([#47](https://github.com/o3co/rs.hocon/issues/47)). The `let root = self.root.clone();` workaround turned out to be unnecessary because `self.root` is already a `&'a ResObj` reference — copying the reference value (not the underlying `ResObj`) is enough to decouple the read of `self.root` from the `&mut self` borrow `resolve_res_obj` acquires.

### Fixed — S10.8 spec compliance

- **Unquoted space-concat in field keys now accepted as a single key** ([#66](https://github.com/o3co/rs.hocon/issues/66)). Per HOCON spec L317 ("string value concatenation is allowed in field keys") and L553-560 (`a b c : 42` is equivalent to `"a b c" : 42`), space-separated unquoted tokens before the `:`/`=`/`{`/`+=` separator must merge into a single key. Previously `foo bar = 1` errored with `unexpected token after key: Unquoted`; now it parses as key `"foo bar"`. The fix extends `parse_key` in `src/parser.rs` with a space-concat continuation branch: when the next key token has `preceding_space`, the first dot-split piece merges into the LAST existing segment with a literal space; any remaining dot-split pieces become new path segments. Quoted+unquoted mixed concat (`"foo bar" baz = 1`) and inline-object shorthand (`a b { x = 1 }`) work transitively. A leading `.` in the spaced-in token still acts as a path separator per S11.1, not a literal: `a .b = 1` → `["a", "b"]` and `a.b .c = 1` → `["a", "b", "c"]` (the leading dot is NOT folded into the previous segment). Cross-impl with [ts.hocon PR #128](https://github.com/o3co/ts.hocon/pull/128).

### Fixed — S17.6 spec compliance

- **`get_string()` on a null-typed scalar now errors instead of returning `Ok("null")`** ([#80](https://github.com/o3co/rs.hocon/issues/80)). Per HOCON spec L1252, "if the application asks for a specific type and finds null instead, that should usually result in an error" — including `String`. Previously `get_i64` and `get_bool` on null correctly errored but `get_string` returned the raw `"null"` literal. The fix adds a `ScalarType::Null` guard at the top of `get_string`, matching the existing behaviour of the other typed getters.

### Fixed — S13b.2 spec compliance

- **`+=` on a non-array prior value now errors instead of silently wrapping** ([#72](https://github.com/o3co/rs.hocon/issues/72)). Per HOCON spec L732, `a += b` is sugar for `a = ${?a} [b]`; when the prior value of `a` is not an array, this must produce a resolve-time error. Previously the resolver silently wrapped the non-array as a single-element array (`a = 42; a += 1` produced `Array([42, 1])`). The fix returns `ResolveError` in `resolve_append` when `existing` is not an array.

## [1.4.1] - 2026-05-22

Cross-impl bugfix release: addresses [go.hocon#105](https://github.com/o3co/go.hocon/issues/105) (cgordon-reported Lightbend divergence on empty/comment-only includes) at the rs.hocon layer, and pins go.hocon#106 (include-ordering / self-ref-through-include) which already worked correctly here. Pure include-path behaviour; no public API changes; safe drop-in upgrade from v1.4.0.

### Tests

- **Cross-impl regression tests for include ordering ([go.hocon#106](https://github.com/o3co/go.hocon/issues/106))**. Pin Lightbend-equivalent semantics for `include` directives — scalar override, parent-after-include, self-referential append through include, both-object deep-merge, nested-include scope isolation, and sequential includes — so the existing correct behaviour does not regress when the merge logic is touched. No production-code change; `rs.hocon`'s `deep_merge_res_obj_into` already implements src-wins + prior-capture.

### Changed — include path

- **Empty / comment-only / whitespace-only included files contribute an empty config** ([go.hocon#105](https://github.com/o3co/go.hocon/issues/105), Lightbend compatibility). Previously, `include "empty.conf"` (or comment-only / whitespace-only / BOM-only content) errored with `empty file is not a valid HOCON document (HOCON.md L130)`. This blocked the common optional-override-file pattern. The carve-out is **narrow** — applies only to the file-include code path in `load_file_include`; top-level parses (`parse("")`, `parse_file` on a top-level empty file) and E11 `include package(...)` are unchanged. Cross-impl with [go.hocon PR #110](https://github.com/o3co/go.hocon/pull/110) and [ts.hocon PR #122](https://github.com/o3co/ts.hocon/pull/122).

## [1.4.0] - 2026-05-21

### Added — E12 deferred substitution resolution (external request via [go.hocon#99](https://github.com/o3co/go.hocon/issues/99))

This release adds the Lightbend-aligned `parse_string_with_options` →
`with_fallback` → `resolve()` lifecycle. Existing `parse` / `parse_file`
behaviour is unchanged (still parse-and-resolve in one call); the new API
surface is purely additive. Requested by [@cgordon](https://github.com/cgordon) (see [go.hocon#99](https://github.com/o3co/go.hocon/issues/99) — the cross-impl ask landed in the go.hocon issue tracker; ts.hocon/rs.hocon PRs numbered 99 are unrelated CI PRs).

**New entry points:**
- `parse_string_with_options(input, ParseOptions)` and
  `parse_file_with_options(path, ParseOptions)` — `ParseOptions::defaults().with_resolve_substitutions(false)`
  produces an unresolved `Config` (`is_resolved()` is `false` when `${...}` is present).
- `from_map(serde_json::Map, origin) -> Result<Config, ConfigError>` (**serde feature**) —
  construct a resolved `Config` from a `serde_json` map.
  Lightbend `ConfigValueFactory.fromMap` parallel.
- `empty(origin) -> Config` — always-resolved empty `Config`.
  Lightbend `ConfigFactory.empty` parallel.

**New methods on `Config`:**
- `resolve(ResolveOptions) -> Result<Config, HoconError>` — phase-2 substitution
  resolution over the whole merged fallback stack. Idempotent on already-resolved configs.
- `resolve_with(source: &Config, ResolveOptions) -> Result<Config, HoconError>` —
  resolves receiver using source for substitution lookup. Source keys are NOT merged
  into the result. Precondition: source must be resolved.
- `is_resolved() -> bool` — whole-config resolution state per E12 decision 11.
- `with_fallback(&Config) -> Config` — now accepts unresolved operands; preserves
  substitution placeholders into the merged tree.  Receiver-wins semantics unchanged.

**New types:**
- `ParseOptions` — builder via `ParseOptions::defaults()` and `with_resolve_substitutions(bool)`,
  `with_origin_description(String)`. `ParseOptions` struct literal is **not** a valid
  invocation (documented; `defaults()` enforces Lightbend default of `true`).
- `ResolveOptions` — builder via `ResolveOptions::defaults()` and
  `with_use_system_environment(bool)`, `with_allow_unresolved(bool)`.

**New errors:**
- `NotResolvedError` — returned (wrapped in `HoconError::NotResolved`) when a getter
  is called on a path whose value contains an unresolved substitution placeholder.
  Per E12 decision 12.

**Cross-spec amendments** (no behavioural change for callers using the existing fused API):
- S13a × WithFallback: self-reference lookback (`${?a}` / `${a}`) walks across fallback
  layers.  Receiver `a = ${?a} extra` with fallback `a = base` resolves to `"base extra"`.
- S10 × AllowUnresolved: type-incompatible concat errors surface even under
  `allow_unresolved = true`; only missing-value errors are deferred.
- Optional `${?x}${?y}` where all operands are undefined → field omitted from result
  (HOCON.md §Substitutions L626–L645 concat materialisation rule).
- Deferred concat placeholder survives under `allow_unresolved=true` when all operands
  are unresolved mandatory substitutions; getter on that path raises `NotResolved`.

**Spec source:** [xx.hocon#37](https://github.com/o3co/xx.hocon/issues/37) /
E12 in `docs/extra-spec-conventions.md`.

### Added — E11 `include package("id", "file")` qualifier (feature-gated, default off)

New optional Cargo feature `include-package` (no new dependencies — uses `std` only)
enables the `include package(...)` syntax per xx.hocon cross-impl convention E11.
Spaced form `include package ("id", "file")` is also supported for consistency with
the existing `file(...)` qualifier.

Public API additions (only compiled when `features = ["include-package"]`):

- **`hocon::Parser`** — new public struct with consuming builder API:
  - `Parser::new() -> Self`
  - `Parser::register_package(self, identifier, file, content) -> Self`
  - `Parser::parse(self, input: &str) -> Result<Config, HoconError>`
  - `Parser::parse_file(self, path: impl AsRef<Path>) -> Result<Config, HoconError>`
- **Cascade convention**: downstream packages expose `pub fn register(parser: Parser) -> Parser`
  so callers can chain registrations: `pkg_b::register(pkg_a::register(Parser::new())).parse(…)`.
- **`AstNode::PackageInclude`** (internal `pub(crate)` variant) — not public API.
- **`IncludeKey::Package`** variant on the resolver's internal cycle-detection enum.

Behaviour:

- Registry miss is always a `HoconError` (required semantics apply unconditionally per E11 decision 7).
- Empty registered content returns an empty merge object (not a parse error — E11 carve-out).
- Circular package includes are detected and rejected (`ResolveError`).
- File argument is validated post-unescaping: non-empty, forward-slash separators, no absolute path.
- Identifier and file lookups are case-sensitive (E11 decision 5).
- Panic on duplicate `(identifier, file)` registration with different content; idempotent re-registration of byte-identical content is allowed.

### Changed

- **CI: content-addressable testdata cache** (closes [#101](https://github.com/o3co/rs.hocon/issues/101)). `.github/workflows/test.yml` and `.github/workflows/publish.yml` previously used `actions/cache@v5` with `key: xx-hocon-expected-${{ hashFiles('.xx-hocon-version') }}`. The hash evaluated BEFORE the cache restore step ran, but `.xx-hocon-version` is gitignored and absent on fresh checkouts — so the key collapsed to a constant and cache entries shared the same slot. Split into `actions/cache/restore@v5` (matches via `restore-keys`) + `actions/cache/save@v5` (writes with the post-fetch hash, gated on `make testdata` success). No production code touched.

## [1.3.0] - 2026-05-21

v1.3 is a spec-compliance bugfix release. The implementation has been corrected to match the HOCON spec and Lightbend typesafe-config reference behavior across several previously-divergent areas (E8 value-position lexing + leading-zero canonicalization, single-letter byte units, `include` key reservation, concat type-checking, empty-file rejection, `.properties` object-wins, duration/bytes default unit, S13c env-var list). The spec did not change; the parser was simply wrong in places.

A subset of these fixes change observable runtime behavior. The most likely user-visible change is **S21.4** — single-letter byte units (`K`/`M`/`G`/`T`/`P`/`E`) now map to powers of two instead of SI decimal (`1K` was 1,000; now 1,024 — per HOCON.md L1385 java `-Xmx` convention, confirmed against Lightbend 1.4.3). If your `.conf` files use single-letter units and you rely on the numeric result, audit `get_bytes` call sites. Multi-letter forms (`KB`/`MB`/`GB`/`TB`) remain SI decimal and are unchanged. Other fixes have narrow practical impact — read `### Changed` / `### Fixed` below if your CI fails to upgrade cleanly. We elected MINOR (not MAJOR) because no API or architectural changes occurred; v2.0 is reserved for parser/lexer rewrites or similar structural shifts.

### Changed

- **E8 amendment — Lightbend reading of HOCON.md L270-276** ([xx.hocon#31](https://github.com/o3co/xx.hocon/issues/31), [xx.hocon#32](https://github.com/o3co/xx.hocon/pull/32) commit `dd102e8`).
  xx.hocon's extra-spec-conventions E8 was rewritten to adopt Lightbend's pragmatic reading of HOCON.md L270-276: "begin" = **value-position begin** (first component of a concatenation), not token-position begin at any lexer offset. rs.hocon retracts the v1.2.0 strict-spec posture (see the v1.2.0 retraction note below) and now matches:

  - **Reverted BREAKING from v1.2.0** — `a = -foo`, `a = -bar`, `a = -` now lex as unquoted strings (`{"a":"-foo"}` / `{"a":"-"}`), matching Lightbend. The v1.2.0 reject was correct for the strict-spec reading at the time but is superseded by the E8 amendment. RFC 8259's JSON-number grammar requires a digit after `-`, so bare `-` / `-foo` fall outside L270's disallow scope.
  - **Concat-continuation now accepted** — `b = ${a}-bar` (and the symmetric `${a}.bar` / `${a}1bar` / `"foo"-bar` cases) resolves to the expected unquoted concat (e.g. `"foo-bar"`). Previously rejected by the strict `-` reject at the lexer's unquoted-start branch. Driven by external issue [xx.hocon#31](https://github.com/o3co/xx.hocon/issues/31) — first issue from outside o3co (@cgordon).
  - **F3 BREAKING** — `a = 01` now resolves to number `1` with normalized `ScalarValue.raw = "1"`. Pre-E8, rs.hocon stored `raw = "01"` (the `f64::parse` path preserved the original text); JSON serialization already produced `1` via the i64-first serializer, but `get_string("a")` returned `"01"`. Post-E8, `parse_scalar_value` does `i64::parse` first and stores the canonical string form (`01` → `"1"`, `-0` → `"0"`), matching Lightbend's `parseLong` behavior. **Migration**: callers using `get_string("a")` on numeric values will now see the canonical decimal form, not the original input text. Callers using `get_i64`/`get_f64`/JSON serialization are unaffected.
  - **Correctness fix — `-inf` / `-nan` no longer classified as numbers** (Codex review on [#98](https://github.com/o3co/rs.hocon/pull/98)). Pre-E8 (and pre-PR), `parse_scalar_value` accepted any token starting with `-` that `f64::parse` could parse — including Rust-specific `-inf` / `-nan` that Lightbend's `parseDouble` rejects. The new "JSON-number-shaped" gate (`-` must be followed by a digit) keeps these on the string path, matching Lightbend. Not a separate BREAKING beyond the E8 changes above — it is a side effect of tightening the number-coercion entry rule.
  - `+` rejection retained in both value-start and concat-continuation positions (HOCON `+=` operator reservation) — `+` is excluded from `is_unquoted_start`, so it cannot open a value or extend a prior token in concat position.
  - Path-element strict checks preserved (out of E8 scope): `parse_subst_body`'s segment-start `-` check and `parse_key`'s per-segment check — these police path-element composition, not value-position unquoted strings. Tests `${-foo}` and `a.-foo = 1` still throw `ParseError`.
  - Known gap retained as `#[should_panic]` tripwire: us15 `a = 1e+x` (Lightbend errors on `+` mid-token at its value-parser layer; rs.hocon currently accepts `+` mid-unquoted run except when followed by `=`).

- **BREAKING (S21.4)**: Single-letter byte abbreviations `K`/`k`/`M`/`m`/`G`/`g`/`T`/`t`/`P`/`p`/`E`/`e`
  now map to **powers of two** (binary) instead of SI decimal, per HOCON.md L1385 java -Xmx convention.

  | Unit | Old value (SI decimal) | New value (binary) |
  | ---- | ---------------------- | ------------------- |
  | `K`/`k` | 1,000 | 1,024 |
  | `M`/`m` | 1,000,000 | 1,048,576 |
  | `G`/`g` | 1,000,000,000 | 1,073,741,824 |
  | `T`/`t` | 1,000,000,000,000 | 1,099,511,627,776 |
  | `P`/`p` | *(not supported)* | 1,125,899,906,842,624 |
  | `E`/`e` | *(not supported)* | 1,152,921,504,606,846,976 |

  **Migration**: callers that expected SI decimal semantics for single-letter units must switch
  to multi-letter forms (`KB` / `MB` / `GB` / `TB` remain SI decimal and are unchanged).
  Example: `1K` was 1,000 bytes; it is now 1,024 bytes. `1024K` was 1,024,000; it is now 1,048,576.

  Background: this corrects a mis-classification — the prior ✅ for S21.4 was based on the
  `get_bytes_no_space` test which exercised `"512MB"` (multi-letter), never single-letter `K`/`M`/`G`/`T`.
  The source comment citing "L1344 as SI decimal short forms" was wrong; HOCON.md L1385 normatively
  says single-letter → powers of two, confirmed by Lightbend typesafe-config 1.4.3.

### Fixed

- **`parse_duration` overflow guards** (closes #95, non-breaking):
  Integer path now uses `checked_mul` on `u64` instead of `(n as f64 * unit) as u64`
  which silently saturated for large `n` values. Fractional path now checks the
  product against `2f64.powi(64)` (the exact f64 value of 2^64) before the
  `as u64` cast — `(n as f64 * unit) as u64` previously rounded up `u64::MAX` to
  `2^64` on cast, masking overflow. Inputs like `"9223372036854775807 weeks"` and
  `"1e30 d"` now correctly return `None` instead of saturating to `Duration::from_nanos(u64::MAX)`.
  Same pattern as the cluster #3h fractional byte overflow fix in `parse_bytes`.

  Additionally, the integer fast-path now parses via `i128` to range-check both
  negatives (rejected per rs's unsigned-`Duration` limitation) AND values up to
  `u64::MAX` — previously the upper half of the representable nanos range was
  rejected as "parse error" rather than overflow.

- **S3.1 — Empty file is invalid** (Phase 6 #3h):
  `parse` and `parse_file` (and their `_with_env` variants) now return a `ParseError` for
  empty documents — including empty strings, whitespace-only, newlines-only, comment-only,
  BOM-only, and mixed whitespace+comment inputs — per HOCON.md L130 ("empty files are invalid
  documents"). Explicit empty objects (`{}`) and documents with at least one field are unaffected.

- **S23.4 — Properties dotted-key conflict: object wins** (Phase 6 #3h, non-breaking):
  When a `.properties` file contains conflicting keys (e.g. `a=hello` and `a.b=world`),
  the resolved value is now deterministically `{a: {b: "world"}}` (object wins, scalar discarded)
  per HOCON.md L1485.

  Two bugs in `set_nested` (`src/properties.rs`) are corrected:
  - **Leaf overwrite bug**: `a=hello` after `a.b=world` was being silently overwritten by the
    scalar, reversing the object-wins rule.
  - **Non-leaf scalar stranding bug**: when `a=hello` appeared before `a.b=world`, the
    `if let HoconValue::Object(inner) = entry` pattern failed silently on the scalar, causing
    `a.b` to be dropped on the floor (silent data-loss).

  Additionally, property keys are now **processed in sorted order** so the conflict direction
  is deterministic regardless of input line order (mirrors go.hocon's `sort.Strings(keys)`
  and the requirement in HOCON.md L1476-1479).

  Background: this corrects a mis-classification — the prior ✅ for S23.4 was based on
  `converts_to_hocon_value` which exercised `"a.b=1\nc=hello"` (no conflict path).

### Added

- **`Period` struct** (Phase 6 #3d — S18 review fix):
  New public `Period { years: i32, months: i32, days: i32 }` struct, marked `#[non_exhaustive]`
  so future fields can be added without a breaking change. Re-exported from the crate root as
  `hocon::Period`. Constructed via `Period::new(years, months, days)`.

- **`get_period` / `get_period_option` accessors** (Phase 6 #3d):
  New methods on `Config` for reading HOCON period values. Returns `Period` (no `chrono`
  dependency). Supported units: `d`/`day`/`days` (default), `w`/`week`/`weeks` (× 7 days),
  `m`/`mo`/`month`/`months`, `y`/`year`/`years`.
  Negative periods are permitted (signed `i32` fields, matching Lightbend).

### Fixed

- **S18.4 — string value with no unit → family default unit** (Phase 6 #3d):
  All three unit families now correctly interpret a bare number string as the family default:
  duration → milliseconds, period → days, bytes → bytes (HOCON.md L1290 / L1301 / L1321 / L1341).
  Previously `parse_duration` returned `None` for no-unit strings, causing `get_duration` to error.

  Changes:
  - `parse_duration`: added `""` arm (ms default); switched `.trim()` → HOCON_WS trim;
    added integer pre-classification regex `[+-]?[0-9]+` to match Lightbend `Long.parseLong`
    vs `Double.parseDouble` per-family split.
  - `parse_bytes`: switched `.trim()` → HOCON_WS trim; changed `.round()` → `as i64`
    truncation to match Lightbend `BigDecimal.toBigInteger()` semantics.
  - `get_bytes`: added negative-accessor rejection on both the string path and the bare-number
    path — byte sizes must be non-negative regardless of source
    (Lightbend `getBytesBigInteger` positive-only invariant; ub04).
  - `parse_period` (new): integer-only (fractional rejected per Lightbend `Integer.parseInt`);
    default unit days; units as above.
  - `is_hocon_whitespace` in `src/lexer.rs` promoted to `pub(crate)` for reuse.

  **rs-specific limitation** — `get_duration` returns `Err` for negative duration strings
  (e.g. `"-500"`). `std::time::Duration` is unsigned, whereas Lightbend's `java.time.Duration`
  is signed. The `ud06` conformance test in `tests/units_default_test.rs` asserts `is_err()`
  with a comment documenting this divergence.

- **S12.5 — `include` reserved at start of key path** (Phase 6 #3e):
  Unquoted `include` at the start of a key path expression (including the dotted form
  `include.foo = 1`) is now a parse error per HOCON.md L570. The bare forms
  (`include = 1`, `include : 1`, `include += [1]`, `include { ... }`) were already
  rejected via the include-statement branch; this fix adds the dotted case.
  Quoted `"include"` and non-initial `foo.include` are unaffected.
  Closes #71.

- **S10.4/S10.13/S10.19 — concat type-check tightening** (Phase 6 #3b):
  `join_pair` in the substitution resolver now returns `ResolveError` for every
  spec-disallowed value-concatenation type pair instead of silently coercing.
  Closes #65, #67, #68.
  - **S10.4** (`array + object` / `object + array`): after the S15 numeric-object-to-array
    bridge attempt returns `None`, the pair is now rejected as a type error per HOCON L385.
    Previously, the unconverted object was pushed into the array.
  - **S10.13** (`array + scalar` / `scalar + array` / `scalar + object` / `object + scalar`):
    all four pairs now raise `ResolveError` per HOCON L373. The go.hocon-style
    "append scalar to array" path is removed from rs.hocon.
  - **S10.19** (substitution-resolved object/array mixed with the other structured type):
    handled by the same `join_pair` fix — `joinPair` operates on resolved values, so
    the substitution-resolved case is identical to the literal case.
  - **S10.15** (quoted whitespace between structured substitutions): incidentally fixed as
    a side effect — a quoted `" "` scalar between two object/array substitutions now
    triggers the S10.13 scalar+structured error.
  - The S15 numeric-object-to-array bridge (`{"0":"a","1":"b"} concat [1]`) is preserved.
  - Conformance fixtures: `xx.hocon testdata/hocon/concat-errors/ce01–ce15` wired in
    `tests/concat_errors_test.rs`.

### Added

- **S13c — `${X[]}` / `${?X[]}` env-var list expansion** (Phase 6 #3g): substitution
  bodies now accept a literal `[]` suffix signalling env-var-list expansion. The lexer
  `parse_subst_body` recognises the `[]` suffix (E7: ASCII space/tab before `[` is
  tolerated); the resolver's new `resolve_env_list` helper scans `NAME_0`, `NAME_1`, …
  until the first absent key and returns an `Array` of strings. Empty-string elements
  are preserved (stop on absent key, not empty value). Required substitution with no
  `_0` element raises `ResolveError`; optional form drops the key.
  - **E6 compliance** (config-defined wins): when the substitution path resolves to a
    config value, the `[]` suffix is a no-op — env vars `NAME_*` are not consulted.
  - **E7 compliance** (whitespace before `[]`): `${X []}` and `${X\t[]}` parse
    identically to `${X[]}`.
  - **S13c.5 enforcement**: scalar env fallback (`NAME` without suffix) is suppressed
    when `list_suffix=true` — only `NAME_0`, `NAME_1`, … are consulted.
  - Conformance tests: `tests/env_var_list_test.rs` with fixtures ev01–ev11 from
    `xx.hocon/testdata/hocon/env-var-list/`.

### Changed

- **BREAKING (rare)**: `SubstPayload` gains a new public field `list_suffix: bool`
  and is now `#[non_exhaustive]`. `SubstPayload` IS publicly re-exported from
  the crate root (see `lib.rs`), so downstream crates that constructed it via
  struct literal or pattern-matched all fields exhaustively need to update.
  Migration: add `list_suffix: false` to existing struct literals (or use
  `Default` once it's added in a future release), and add `..` to exhaustive
  patterns. Most consumers should be unaffected — `SubstPayload` is primarily
  an internal pipeline value produced by the lexer and consumed by the resolver.

  `AstNode::Substitution` also gains `list_suffix: bool` and is now
  `#[non_exhaustive]`, but the `parser` module is `pub(crate)` so this is NOT
  a public-API change. (Internal callers in `structure_builder.rs` are updated
  in this same commit.)

  Rationale for taking `#[non_exhaustive]` in this release: future field
  additions on these types would otherwise each be breaking; installing the
  discipline now (in the same minor release that adds the first such field)
  amortizes the migration cost to a single update.

## [1.2.0] - 2026-05-18

### Changed

- **BREAKING (S8.6)**: `a = -foo`, `a = -bar`, `a = -` and other `-`-not-followed-by-digit inputs are now lex errors. Per HOCON.md L270–276, a leading `-` must begin a number literal (i.e. be followed by a digit). Previously these were silently accepted as unquoted strings (`"-foo"`, `"-"`). The same rule is applied to substitution paths (`${-foo}` rejected) and dotted key segments (`a.-foo = 1` rejected). Mitigation: quote the value (`a = "-foo"`). Note: this is intentionally stricter than Lightbend's reference implementation, which falls back to unquoted on number-parse failure. Digit-leading inputs (e.g. `123abc`, `01`, `1e+x`) are unaffected — rs.hocon's token model has no separate `Number` kind, so the resolved value continues to match Lightbend's value-concat output for the common cases (see `docs/spec-compliance.md` §S8.6 for the remaining gaps tracked under #63).

  > **⚠ Retracted by E8 amendment (2026-05-20)**: the value-position `-` reject described above was reverted in the [1.3.0] section. xx.hocon E8 was rewritten to adopt Lightbend's pragmatic reading of HOCON.md L270-276 ([xx.hocon#31](https://github.com/o3co/xx.hocon/issues/31), driven by external report @cgordon). The substitution-body and dotted-key-segment strict checks are NOT retracted — those remain in force as out-of-E8-scope path-element rules.
- Substitution body tokenization: `${...}` internals are now tokenized
  by a dedicated `parse_subst_body` in the lexer, matching Lightbend
  `PathParser` + `WhitespaceSaver` semantics. Quoted segments receive
  full JSON escape expansion; whitespace between two simple values is
  preserved as part of the segment text; whitespace around `DOT` or at
  the body edges is discarded.
- `SubstPlaceholder.segments` is now `Vec<Segment>` (text + source
  position) instead of `Vec<String>`. `AstNode::Substitution.segments`
  follows suit.
- Unified `TokenKind::Substitution` and `TokenKind::OptionalSubstitution`
  into a single `Substitution` kind; optionality lives in
  `SubstPayload.optional`.

### Fixed

- `${"a\nb"}` now decodes the `\n` escape to an actual newline in the
  segment text (previously kept literal backslash-n).
- Invalid escapes like `${"a\xb"}` are rejected at lex time with
  `invalid escape sequence`.
- `${"a" "b"}` produces a single segment `["a b"]` with whitespace
  preserved between simple values (previously rejected / mis-split).
- `${""}` resolves to the empty-string key correctly (closes #38).
- Path errors (`${}`, `${.foo}`, `${foo.}`, `${foo..bar}`) are detected
  at lex time with a specific error message.
- `${foo.}` trailing-dot error now reports position at the offending dot
  instead of at the `${` start.

## [1.1.0] - 2026-04-05

### Changed

- **Scalar internal representation**: `ScalarValue` changed from enum (`String`/`Int`/`Float`/`Bool`/`Null` variants) to struct `{raw: String, value_type: ScalarType}`. Scalars now store the original text and a type discriminant instead of converted Rust values. This eliminates type erasure (e.g., `0100` → `100`) and preserves original text.
- `get_string()` now returns `raw` for **all** scalar types (number, boolean, null), matching Lightbend behavior.
- Env var lookup uses raw dot-join instead of `segments_to_key` (no quoting), matching Lightbend behavior.

### Fixed

- `.33` (no leading zero) now correctly classified as string, not number — aligned with Lightbend reference implementation.
- `get_i64()` f64 fallback restricted to float-like literals only — prevents silent saturation on overflow for integer-like strings (e.g., `"9223372036854775808"`).
- `get_duration()` / `parse_duration()` reject negative values instead of wrapping via `as u64`.
- `get_duration()` guards against `Duration::from_secs_f64` panic on very large values.
- `get_bytes()` rejects bare float numbers that would silently round.
- Serde `parse_int_from_scalar`: removed dead code path, restricted f64 fallback to float-like literals.
- Quoted-key include relativization: `${"a.b".c}` inside included files now resolves correctly.
- `include file("path")` now resolves relative to the process working directory (or as absolute), not relative to the including file's directory, matching the HOCON spec.
- `tempfile` dev-dependency pinned to `<3.20` for MSRV 1.82 compatibility.

### Added

- `ScalarType` enum and `ScalarValue` struct exported from crate root.
- `#[non_exhaustive]` on `ScalarType` and `ScalarValue`.
- Substitution path segments: `SubstPlaceholder` uses `segments: Vec<String>` for correct quoted-key handling.

## [1.0.0] - 2026-04-04

### Added

- `HoconError` unified error type for parse functions (preserves Parse, Resolve, Io variants)
- `#[non_exhaustive]` on all public types for semver safety
- `DeserializeError` re-exported from crate root
- `include required()` and `include required(file())` directives
- Circular include detection with include stack
- Performance benchmarks in README
- Library comparison tables in README (vs hocon-rs, vs config-rs)
- Security Considerations section in README
- Known Limitations section in README
- `Debug`, `Clone`, `PartialEq` derives on `Config`

### Fixed

- Include probe order: `.properties → .json → .conf` (`.conf` wins)
- Error on unknown escape sequences in quoted strings
- Unquoted string forbidden characters aligned with HOCON spec (`?!@*&^\`)

### Changed

- **Breaking:** Crate renamed from `o3co-hocon` to `hocon-parser`
- **Breaking:** Parse functions return `Result<Config, HoconError>` instead of `Result<Config, ParseError>`
- **Breaking:** Serde internal types (`HoconDeserializer`, `HoconMapAccess`, `HoconSeqAccess`) hidden from public API
- **Breaking:** `#[non_exhaustive]` added to `HoconValue`, `ScalarValue`, `ParseError`, `ResolveError`, `ConfigError`, `DeserializeError`
- Cross-language spec alignment with ts.hocon and go.hocon
- README: "zero-copy lexer" corrected to "hand-written lexer"

## [0.1.2] - 2026-03-30

### Fixed

- Use official Apache 2.0 LICENSE text (was incorrectly AI-generated)

## [0.1.1] - 2026-03-30

### Fixed

- Set MSRV to 1.82 (required by indexmap 2)
- Apply `cargo fmt` formatting
- Fix Windows line ending issue in Lightbend test suite
- Add CI workflows for test (multi-OS, MSRV) and lint (clippy, fmt)
- Rename crate to `o3co-hocon` (lib name remains `hocon`)

## [0.1.0] - 2026-03-30

### Added

- Full HOCON lexer and recursive-descent parser
- Substitution resolution (`${foo}`, `${?foo}`) with cycle detection
- `include` directive support (file, classpath, URL) with relative path resolution
- Object merging and array concatenation per the Lightbend HOCON specification
- String, array, and object value concatenation
- `Config` API with typed getters: `get_string`, `get_i64`, `get_f64`, `get_bool`, `get_config`, `get_list`
- `Option` variants for all typed getters
- Duration parsing (`get_duration`) supporting ns, us, ms, s, m, h, d units
- Byte-size parsing (`get_bytes`) supporting B, KB, KiB, MB, MiB, GB, GiB, TB, TiB
- Dot-separated path expressions for nested value access
- `has()` for key existence checks and `keys()` for top-level key listing
- `with_fallback()` for deep-merging configurations
- Environment variable substitution
- Optional Serde deserialization support (`serde` feature flag)
- Lightbend equivalence tests (equiv01 through equiv05)

[Unreleased]: https://github.com/o3co/rs.hocon/compare/v1.15.0...HEAD
[1.15.0]: https://github.com/o3co/rs.hocon/compare/v1.14.6...v1.15.0
[1.14.6]: https://github.com/o3co/rs.hocon/compare/v1.14.5...v1.14.6
[1.14.5]: https://github.com/o3co/rs.hocon/compare/v1.14.4...v1.14.5
[1.14.4]: https://github.com/o3co/rs.hocon/compare/v1.14.3...v1.14.4
[1.14.3]: https://github.com/o3co/rs.hocon/compare/v1.14.2...v1.14.3
[1.14.2]: https://github.com/o3co/rs.hocon/compare/v1.14.1...v1.14.2
[1.14.1]: https://github.com/o3co/rs.hocon/compare/v1.14.0...v1.14.1
[1.14.0]: https://github.com/o3co/rs.hocon/compare/v1.13.1...v1.14.0
[1.13.1]: https://github.com/o3co/rs.hocon/compare/v1.13.0...v1.13.1
[1.13.0]: https://github.com/o3co/rs.hocon/compare/v1.12.0...v1.13.0
[1.12.0]: https://github.com/o3co/rs.hocon/compare/v1.11.0...v1.12.0
[1.11.0]: https://github.com/o3co/rs.hocon/compare/v1.10.0...v1.11.0
[1.10.0]: https://github.com/o3co/rs.hocon/compare/v1.9.0...v1.10.0
[1.9.0]: https://github.com/o3co/rs.hocon/compare/v1.8.0...v1.9.0
[1.8.0]: https://github.com/o3co/rs.hocon/compare/v1.7.1...v1.8.0
[1.7.1]: https://github.com/o3co/rs.hocon/compare/v1.7.0...v1.7.1
[1.7.0]: https://github.com/o3co/rs.hocon/compare/v1.6.1...v1.7.0
[1.6.1]: https://github.com/o3co/rs.hocon/compare/v1.6.0...v1.6.1
[1.6.0]: https://github.com/o3co/rs.hocon/compare/v1.5.2...v1.6.0
[1.5.2]: https://github.com/o3co/rs.hocon/compare/v1.5.0...v1.5.2
[1.5.0]: https://github.com/o3co/rs.hocon/compare/v1.4.1...v1.5.0
[1.4.1]: https://github.com/o3co/rs.hocon/compare/v1.4.0...v1.4.1
[1.4.0]: https://github.com/o3co/rs.hocon/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/o3co/rs.hocon/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/o3co/rs.hocon/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/o3co/rs.hocon/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/o3co/rs.hocon/compare/v0.1.5...v1.0.0
[0.1.2]: https://github.com/o3co/rs.hocon/releases/tag/v0.1.2
[0.1.1]: https://github.com/o3co/rs.hocon/releases/tag/v0.1.1
[0.1.0]: https://github.com/o3co/rs.hocon/releases/tag/v0.1.0
