# Saltpine server

For playing [Saltpine Isles](https://saltpine-isles.github.io/) together: it serves the game and keeps one world that everybody on it shares. It is the same game and the same code as the page you can play alone, from two other repositories that come along as submodules: the [engine](https://github.com/saltpine-isles/saltpine) and the [art](https://github.com/saltpine-isles/saltpine-art).

```sh
git clone --recurse-submodules https://github.com/saltpine-isles/saltpine-server
cd saltpine-server
docker compose up -d --build
```

Then open http://localhost:8742. A ZIP download will not do: it leaves the submodules out.

Without Docker, with Node 22 or later: `node engine/tools/join.mjs site art && node server.mjs`.

To update: `git pull --recurse-submodules`, then `docker compose up -d --build` again. Open pages notice and reload.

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
| `WORD` | A word everybody has to enter once. Without one there is no login at all |
| `PROXY=1` | It stands behind a proxy of yours: take visitors' addresses from the last entry of `X-Forwarded-For` |
| `OFFER` | What there is besides the board: `above,walk,workshop,wardrobe`. Also `games` |
| `ART=0` | The base game alone, without the art part and its license |
| `BRING=0` | Nobody may bring worlds from files |
| `SEA` | How far a world may grow, in stretches of sea across: `1`, `2`, `4` (if you say nothing) or `8`. With all of it opened, 4 × 4 has about 300 islands and 8 × 8 about 1,200; the larger one takes about three times the processor time and is too much for a very small machine |
| `OPEN_PORT` | Another port than 8742 |

**On the internet**, put it behind a proxy that does https, such as Caddy, and set `WORD`, `PROXY=1` and `HOSTS`. Everybody who gets in can load, start and delete worlds and change any design, so share the word with friends only.

**No computer that can stay on?** [GOOGLE-CLOUD.md](GOOGLE-CLOUD.md) sets up a server of your own on Google's free machine, https included. We have done it once, with a domain; the page says what has not been tried yet.

## What it keeps

Everything is JSON files in `/data` (the volume `world`): `world.json` is the world being played, `saves/` and `autosave/` the others, `designs/` and `people/` what was made in the workshop and the wardrobe. To back it up, copy the folder. The clock stands still while nobody is watching.

Folders with extra art go into `packs/`: see [ART-PACKS.md](https://github.com/saltpine-isles/saltpine-art/blob/main/docs/ART-PACKS.md).

## Tests

`node engine/tools/join.mjs site art && node test/server.mjs` checks who gets in, what the server takes, and what is still there after it was stopped.

## License

The server and the engine are open source under the [Apache License 2.0](LICENSE). The art is not: it is for noncommercial use only, under the [PolyForm Noncommercial License](https://github.com/saltpine-isles/saltpine-art/blob/main/LICENSE.md). With `ART=0` the server hands out the engine alone, with its two plain boards.
