# InfuSDK

[Rust](rust/) and [Blood](blood/) implement the Infumap item model, utilities, JSON log store and HTTP command listener. Each runs independently. The Infumap server uses Rust.

## Rust

Point your Cargo dependency at the crate directory. For a project beside `infusdk/` in this checkout, use

```toml
[dependencies]
infusdk = { path = "../infusdk/rust" }
```

The public modules are `infusdk::item`, `infusdk::util`, `infusdk::db` and `infusdk::web`. Use `WebApiJsonSerializable` for client payloads and `JsonLogSerializable` for log records.

## Blood

The package uses Blood 0.0.26 and the matching first-party HTTP library. For a local application, list the application and `infusdk/blood` as members of a common workspace. Copy the grants from [workspace.blood](blood/workspace.blood) into that workspace's root manifest. Add this entry to the application's `deps` and run `blood pkg lock` at the workspace root.

```blood
Dep { name: "infusdk", caps: [.Clock, .Fs, .Net, .Process, .Random, .Scheduler] }
```

This example creates a note and prints its public representation.

```blood
namespace client

pub fn main() fails { std.os.Errno, infusdk.Invalid, std.sys.IoError } {
    provide { std.sys.Host } {
        let note = infusdk.Item.new_note(infusdk.EMPTY_UID, [5], infusdk.Vector { x: 0, y: 0 }, 240, .Child, "Hello", 0)?
        std.sys.Stdio.write_out(note.to_api_json()?)?
    }
}
```

- Use `Item.new` for any item type, set the type-specific fields, and call `validate()`. Work fields live directly on [Item](blood/src/model.blood).
- Use `Item.from_api_json` and `item.to_api_json()` at the client boundary. Direct `std.json.encode(item)` includes internal fields such as work execution grants.
- Use `open_item_store(path, version)` with one writer per log. The version must match the descriptor. `update` writes a diff and `replace` writes a full record. `update_atomically` returns false if the batch was installed but the directory sync failed. The updated values are already visible in that case.
- Provide an `infusdk.Commands` layer and call `infusdk.listen(port)` to serve `POST /command` on IPv4 loopback. The [listener tests](blood/src/web_tests.blood) show the callbacks for the two get-items modes and update-item. The listener allows cross-origin requests. Implement access checks in the callbacks.

## Tests

From the repository root, run `./test.sh` for the Rust SDK, Blood SDK when installed, and server. To run each SDK independently, use

```sh
cargo test --locked --manifest-path infusdk/rust/Cargo.toml
(cd infusdk/blood && blood pkg fetch && blood --frozen test)
```

Both suites read [the same examples](fixtures/items.jsonl) for all 14 item types. Each row contains a log entry, its API representation, its content hash, and an incremental update.
