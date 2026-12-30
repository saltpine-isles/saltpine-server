# Saltpine server

For playing [Saltpine Isles](https://saltpine-isles.github.io/) together: it serves the game and keeps one world that everybody on it shares. It is the same game and the same code as the page you can play alone, from two other repositories that come along as submodules: the [engine](https://github.com/saltpine-isles/saltpine) and the [art](https://github.com/saltpine-isles/saltpine-art).

```sh
git clone --recurse-submodules https://github.com/saltpine-isles/saltpine-server
cd saltpine-server
docker compose up -d --build
```

Then open http://localhost:8742. A ZIP download will not do: it leaves the submodules out.

Without Docker, with a current Rust, and Node 22 to put the game together: `node engine/tools/join.mjs site art && cargo run --release`.

To update: `git pull --recurse-submodules`, then `docker compose up -d --build` again. Open pages notice and reload.

## Fog, and whose company is whose

Every company has a chart of its own. You see the islands, towns and ships where your own ships have been, and nothing of what others have found. A place once charted stays in sight for good. The Great Beacon is the exception: wherever it is laid, everyone sees it.

A company belongs to the browser that founded it. **Company → Play it elsewhere** shows its code, which lets another browser play it too, and lets you back in if yours forgets. Write it down. A new code sends every other browser out.

A world from before all this keeps going: each company starts with a copy of the chart they shared, and belongs to whoever takes it first. A world holds 40 players' companies at most. Whole worlds cannot be downloaded while there is fog, because a file shows everything; they are in `/data` for whoever runs the server.

## Letting others in

At first only the machine it runs on can reach it. To open it, put a file named `.env` beside `compose.yaml`:

```sh
OPEN_ON=0.0.0.0                       # every network this machine is on, or one address of it
HOSTS=gamebox.local,10.0.0.20      # what people type to reach it, without the port
```

and run `docker compose up -d` again. Players open `http://gamebox.local:8742`, or type that address under **Play with others** in the standalone game.

| Setting | |
|---|---|
| `HOSTS` | Names and addresses it answers to, besides localhost. Anything else is turned away, which also keeps other websites from reaching it through a player's browser |
| `FROM` | Only these networks may come in, for example `10.0.0.0/24`. Empty: whoever can reach it |
| `WORD` | A word everybody has to enter once: twelve letters or more on the internet, and one you use nowhere else. Without one there is no login at all |
| `PROXY=1` | It stands behind a proxy of yours: take visitors' addresses from the last entry of `X-Forwarded-For` |
| `OFFER` | What there is besides the board: `above,walk,workshop,wardrobe`. Also `games` |
| `ART=0` | The base game alone, without the art part and its license |
| `FOG=0` | One chart for everybody, as it was before. Turning fog off forgets the separate charts |
| `TAKE=1` | Worlds may be downloaded as files even though there is fog |
| `BRING=0` | Nobody may bring worlds from files |
| `SEA` | How far a world may grow, in stretches of sea across: `1`, `2` or `4` (if you say nothing), which has about 300 islands with all of it opened. New worlds go no further; `8` only lets in the files of worlds begun when 8 × 8 could still be chosen |
| `OPEN_PORT` | Another port than 8742 |

**On the internet**, put it behind a proxy that does https, such as Caddy, and set `WORD`, `PROXY=1` and `HOSTS`. Give it a name of its own that nothing else uses, and let nobody reach its port but the proxy. Everybody who gets in can load, start and delete worlds and change any design, so share the word with friends only. Fog does not change that, and nothing stops somebody from founding a second company to see another corner of the sea.

**No computer that can stay on?** [GOOGLE-CLOUD.md](GOOGLE-CLOUD.md) sets up a server of your own on Google's free machine, https included. We have done it once, with a domain; the page says what has not been tried yet.

## What it keeps

Everything is JSON files in `/data` (the volume `world`): `world.json` is the world being played, `saves/` and `autosave/` the others, `designs/` and `people/` what was made in the workshop and the wardrobe, `keys.json` whose company is whose. `door.key` is the pass of those who have entered the word: throw it away and start again, and everybody enters it anew; changing the word does the same. To back it up, copy the folder. The clock stands still while nobody is watching.

Folders with extra art go into `packs/`: see [ART-PACKS.md](https://github.com/saltpine-isles/saltpine-art/blob/main/docs/ART-PACKS.md).

## How it is made

The server is Rust: who gets in, the files, the lines to open pages, storage. The rules of the game are the engine's JavaScript, the same files the browser runs, in QuickJS on a thread of their own (`src/game.rs`). So there is one set of rules, and a change to the engine needs none here.

It leans on three packages: `httparse` reads the first lines of a request, `hmac-sha256` is a hash, `rquickjs` brings QuickJS. With what those need it is 13, all built from source. The image holds the server, the game and nothing else, not even a shell.

**Before the word** (`wire.rs`, `door.rs`, and the first half of `answer` in `http.rs`) a stranger can get the page that asks for it, an answer whether it was right, and a sign that the server is alive. Nothing they send reaches the game or a file. Every wait has an end and every size a limit; wrong words count for each address by itself, ten and then one every half minute, so nobody can shut the others out.

**If the game breaks** on a world, the server starts again from what it last kept. The third time within ten minutes it sets that world aside among the autosaves and plays the newest of those instead.

## Tests

`cargo test --release`, and `cargo build --release && node engine/tools/join.mjs site art && node test/server.mjs`, which checks who gets in, what the server takes, and what is still there after it was stopped.

## License

The server and the engine are open source under the [Apache License 2.0](LICENSE). The art is not: it is for noncommercial use only, under the [PolyForm Noncommercial License](https://github.com/saltpine-isles/saltpine-art/blob/main/LICENSE.md). With `ART=0` the server hands out the engine alone, with its two plain boards.
