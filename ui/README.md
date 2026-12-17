# ui

A platform-independent component runtime for Crusty. The library uses Rust 2024,
`no_std` and `alloc`, with no dependencies, unsafe code, compiler plugin, or host
API calls. A platform supplies its own typed elements and a renderer. The host
owns the event loop. Fizz is the planned brand.

## Read this first when writing an app

Import `ui::prelude::*`. Define a component with named props, call hooks in
order, and return a single `Element`. Here `Button` is a typed host element
defined in the [complete counter](fixtures/counter.rs).

```rust
component! {
    fn Counter(cx, props: { initial: i32 }) {
        let count = cx.use_state(|| props.initial);
        let value = count.get();
        let increment = cx.use_callback((), move |()| count.update(|n| n + 1));
        jsx! { <Button value={value} on_click={increment} /> }
    }
}
```

The macro declares a Rust struct named `Counter` and implements `Component`
for it. `props` borrows the struct, and `cx` borrows the mounted instance's
hook slots. `pub fn` makes the struct and fields public. An explicit
`impl Component` works for generic components and existing props structs.

- `jsx! { <Counter initial={1} /> }` is checked as a Rust struct literal.
  Use literals or expressions in braces. All fields are required, including
  explicit `None` for an optional value. Use `Callback<T>` for an event with
  payload `T`. A callback is owned, so capture cloned handles with `move`.
- Paired tags set the `children: Children` field. A component may forward
  children with `Element::fragment(props.children.clone())`. Quoted strings
  and numbers become `Text` hosts. `None`, booleans and `Element::empty()`
  have no host nodes. Group siblings with `<>...</>`.
- For lists, collect `items.iter().map(|item| jsx! { <Row key={item.id}
  item={item.clone()} /> })` into `Children` and embed it as `{rows}`.
  Each list is a fragment. Keys are sibling-local, converted to strings,
  and never sent as props. Duplicate sibling keys panic. Changing a tag
  type or key remounts that subtree. Unkeyed siblings use their position.
- Large JSX expansions can hit the Rust macro recursion limit. Break them
  into smaller components or local expressions. There is no spread syntax.

## Hook guide

| Operation | Behavior |
|---|---|
| `cx.use_state(|| initial)` | Returns a live `State<T>`. Read with `get()` or `with`, write with `set` or `update`. |
| `cx.use_reducer(initial, reduce)` | Returns a value snapshot and a stable typed dispatch callback. |
| `cx.use_ref(initial)` | Returns an `Rc<RefCell<T>>` whose writes do not schedule work. |
| `cx.use_memo(deps, compute)` | Recomputes when the dependency value changes by `PartialEq`. Prefer `Rc<T>` for large results. |
| `cx.use_callback(deps, f)` | Keeps callback identity stable until dependencies change. |
| `cx.use_effect(deps, setup)` | Runs after renderer commit. Return `()` or a cleanup closure. Use `()` dependencies for mount-only setup. |
| `cx.use_context(&theme)` | Reads the nearest value supplied by `theme.provide(value, child)` or the default given to `Context::new`. |

Keep hook calls unconditional and in the same order. The runtime checks slot
count and type. Context reads consume no slot. Owned inputs, handlers and
effect closures must be `'static`. Include captured props in dependencies
when a change should refresh a callback or effect. State writes immediately
change the cell. They do not re-enter the renderer. Handles from an unmounted
component ignore writes.

## Direct attribute writes

Use `Root::new(MutationQueue::default())` when the renderer also receives direct writes to existing nodes. Once mounted, use the ID in that root's Create operation. Here the Button props implement Clone and HostProps.

```rust
root.renderer_mut().set::<Button>(id, |button| button.value = 42)?;
root.flush();
root.renderer_mut().pull_batch(&mut batch);
```

A setter only looks up the ID and edits the typed snapshot. It never walks the tree or schedules a component. Check both `root.is_dirty()` and `root.renderer().has_work()` when deciding to request a frame. Flush component changes before pulling. The queue preserves direct writes to fields absent from a subsequent component patch. Avoid giving the same field two owners.

The first direct write copies the props once. Further writes share that copy until the next structure change or pull. Changed fields are computed against the interval's starting snapshot. Writes that revert vanish. Create, place and remove seal the preceding updates in order, as in Tonic's JS queue. Each root has its own node IDs. Unknown IDs and incorrect prop types return errors. The queue uses a BTreeMap, so lookup scales logarithmically with live node count. The [benchmark](examples/frame.rs) measures this path separately from hook invalidation.

## Platform integration

1. Define a distinct typed props struct for each platform widget. Derive `PartialEq` and declare its fields with `host_props!(Button { value, on_click });`. Implement `IntoElement` using `Element::host(props, children)`. The macro checks that the list covers the fields. The current mask supports up to 64 fields per host. Callback equality uses identity.
2. Use `Root::new(Vec::<Change>::new())` for a pull renderer. Call `root.request_render(view)` for initial or replacement input. Multiple replacements before the next pull keep the last view. Process input and stream items independently. When the renderer has credit, call `root.pull_batch(&mut batch)` with a reusable vector. Apply the entire returned batch in order before its next reuse.
3. `Create` carries the initial host. `Update { id, changed, host }` contains a mask and a shared reference to the final typed props. Inspect `changed.bits()` in declaration order or iterate `changed.names()`. Read only those values from `host.props::<Button>()`. A changed optional field set to `None` clears that attribute. The batch is local to the guest. The adapter must encode only changed fields and keep callback objects local.
4. `Place` inserts or moves a child before the given sibling, or appends it when that anchor is absent. A missing parent denotes the root. `Remove` arrives children first. Unmount explicitly and pull the removals before destroying the renderer.
5. For immediate in-process rendering use `root.render(view)` and `root.flush()` with a custom `Renderer`. These methods commit immediately. Calling them between frame pulls can queue multiple commits. The pull API coalesces by deferring reconciliation until credit. Effects run after the local commit and may dirty the next frame.

Each component queues once per pending frame. The pull sorts mounted paths, discards descendants already covered by a dirty ancestor, restores scoped context and visits only the affected subtrees. Replacing root input still performs a full pass. A dirty component returning a large list can still require a full list diff. Props that change and revert before a pull produce no host update. This implementation handles text as a typed attribute. Tonic's specialized text splices, row-source deltas and native transport are separate work.

The renderer can collect changes for policy-mediated operations. The runtime
contains no platform widgets, network access, or IPC transport. See
[tree tests](tests/tree.rs) for a host that applies real moves and a local
future that schedules a render.

## Shared UI strings

Use `Root::new(SharedQueue::new(pool))` for a host that needs shared text. When the host has frame credit, call `root.flush()` and then `root.renderer_mut().pull_batch(&mut batch)?`. The queue copies only the text on creates and changed string fields after coalescing. If allocation fails, pending values stay local and the queue is ready to retry.

Text children use `UiString`. Use the same type for host props when the app should read from the shared bytes after promotion. Move a Rust string into a handle with `let title: UiString = format!("Café {count}").into();`. A successful pull replaces its heap backing with the pool's UTF-8 lease. Every clone sees this change. `let snapshot = title.read();` gives an immutable view that dereferences to `str`. A view taken before promotion keeps the old bytes alive until that view drops. Assign a new handle to change the text.

Repeated uses of a handle in the same pool reuse one allocation. Equal text from unrelated handles has no global deduplication. Sending to another pool copies the text for that channel and preserves the first backing. An ordinary `String` prop keeps its own storage. The adapter publishes a separate copy for that field. The `host_props!` macro handles flat `UiString`, `String`, `&'static str`, `Box<str>`, `Rc<str>`, `Arc<str>`, `Cow<'static, str>` and their optional forms. Implement `HostProps::visit_strings` for nested layouts.

Iterate `batch.operations()` and encode each changed string field's zero-based index, encoding tag and two reference words. A field with `None` clears the attribute. Keep Rust changes and callbacks local. Tonic's narrow pool buffer carries both UTF-8 and Latin-1, so the UI encoding tag must travel with the descriptor. A reader expecting only legacy Tonic descriptors cannot consume arbitrary UTF-8 directly.

Reserve a transport reference per entry in `batch.pins()` before publication. Each pin corresponds to one non-null field in order. A failed enqueue drops the reserved references. After publishing, call `batch.clear()` immediately. No batch acknowledgement is needed. Each successful send transfers one reference to the queue. The consumer must adopt it exactly once, even when discarding a message. A channel needs a teardown plan for peer death.

See the [lifetime tests](tests/strings.rs), [Tonic adapter](../crusty/tonic_strings.rs) and [transfer prototype](../crusty/transfer.rs). Run `bash crusty/strings.sh` from the project root to test two mappings in one process. The script adds transfer methods to a temporary copy of the sibling Tonic pool. Production IPC and channel teardown remain separate work.

## Reference and scope

Design reference checked against React main revision
[`e1dc39a`](https://github.com/facebook/react/tree/e1dc39a000fdca480a56ed38ea9fbb25c1729037)
on the 2026-12-16 snapshot. These are upstream Flow sources. This is a
Rust implementation with a similar authoring model.

| React source | Rust choice |
|---|---|
| [ReactElementType.js](https://github.com/facebook/react/blob/e1dc39a000fdca480a56ed38ea9fbb25c1729037/packages/shared/ReactElementType.js) | One concrete immutable element with a key. Typed props stay attached to their Rust component. |
| [ReactTypes.js](https://github.com/facebook/react/blob/e1dc39a000fdca480a56ed38ea9fbb25c1729037/packages/shared/ReactTypes.js) | `IntoElement` converts text, optional content, fragments and components. Context is an owned typed handle. |
| [ReactHooks.js](https://github.com/facebook/react/blob/e1dc39a000fdca480a56ed38ea9fbb25c1729037/packages/react/src/ReactHooks.js) | Each component receives its own explicit hook dispatcher. State handles allow live reads and batching. |
| [ReactChildFiber.js](https://github.com/facebook/react/blob/e1dc39a000fdca480a56ed38ea9fbb25c1729037/packages/react-reconciler/src/ReactChildFiber.js) | Rust owns a tree of mounted instances. The reconciler matches sibling keys and types and emits changes for direct host children. |

Reconciliation runs synchronously during a pull. Moves preserve node identity but are not guaranteed
minimal. There is no concurrent scheduling, Suspense, hydration, error
boundaries, portals or React binary compatibility. Generic component wrappers
stay in the app while the tree diff and commit code can be precompiled.

## Verify

Run from the project root. Cargo is only needed for these development tests.

```sh
cargo test --manifest-path ui/Cargo.toml --offline
cargo run --manifest-path ui/Cargo.toml --release --offline --example frame
cargo clippy --manifest-path ui/Cargo.toml --offline --all-targets -- -D warnings
cargo fmt --manifest-path ui/Cargo.toml --check
```
