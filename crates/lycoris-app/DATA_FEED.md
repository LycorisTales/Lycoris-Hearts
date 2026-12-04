# Data Feed

The Data Feed is a read-only progress stream for any app that wants to follow
the game: companion apps, overlays, maps, stats tools. While it is on, the game
answers plain HTTP on a local port: a Server-Sent Events stream of the game's
progress state, pictures and names drawn from the loaded disc, and the files of
a web page placed beside the game. Nothing a client sends changes the game.

Code: [`src/data_feed.rs`](src/data_feed.rs) (server, state, stream) and
[`src/data_feed_art.rs`](src/data_feed_art.rs) (pictures and names).

## Turning it on

- **Settings → Game → Data Feed**: `Off`, `This Device` (listens on
  `127.0.0.1`) or `Local Network` (listens on every address of the machine, so
  other devices on the network can connect). The settings file stores it as
  `data_feed = off | this_device | local_network`.
- **`--data-feed`** launch argument: on for this launch (This Device) whatever
  the setting says; prints `Data Feed: http://127.0.0.1:PORT/` once listening.

Not available on iOS.

## Ports

The feed takes the first free port of **47100–47109**. Each running copy of the
game takes the next free one, so a client that wants every copy can probe the
whole range. If none is free the setting says so and nothing listens.

## Requests

| Rule | Answer |
|---|---|
| Only `GET` | `405 Method Not Allowed` otherwise |
| On Local Network, the connecting device must have a local address: this machine, `10.x.x.x`, `172.16–31.x.x`, `192.168.x.x` or link-local `169.254.x.x` | connection closed unanswered |
| `Host` must be `127.0.0.1:PORT` or `localhost:PORT`; on Local Network also any IPv4 address with the port | `403 Forbidden` otherwise |
| A browser's `Sec-Fetch-Site`, when sent, must be `same-origin` or `none`, and its `Origin`, when sent, must be `http://` plus the `Host` | `403 Forbidden` otherwise |
| Request head at most 8 KiB, sent within 5 s | connection closed |
| At most 32 open connections, 8 of them feed streams | `503 Service Unavailable` (`Busy`) for a ninth stream |

The address rule keeps the feed off the internet even if the port is
forwarded to this machine. The `Host` rule keeps web pages on other sites from
reading the feed through a name pointed at this machine, and the browser
headers keep them from loading anything from it at all, pictures included.
Responses carry `Cache-Control: no-store` and no CORS headers: a browser page
uses the feed only when the feed serves it (see
[Serving a web page](#serving-a-web-page)). Native apps send neither browser
header and connect directly.

| Path | Serves |
|---|---|
| `/feed` | The event stream |
| `/art/...` | Pictures (PNG) and data (JSON) from the disc |
| `/`, `/name.ext`, `/a/b/name.ext` | Files of a web page placed beside the game |

## The event stream: `GET /feed`

`Content-Type: text/event-stream`. Each message is

```
event: NAME
data: JSON
```

followed by a blank line. While nothing changes the server sends a
`: keepalive` comment every 15 seconds. The game builds states only while at
least one stream is connected, at its live-state cadence.

### `hello`

Sent once, first.

```json
{"protocol":1,"app":"Lycoris Tales","version":"…","port":47100,"pid":1234,"day_ticks":5184000}
```

| Field | Meaning |
|---|---|
| `protocol` | Bumped when a message's meaning changes. This document describes protocol 1 |
| `app`, `version` | The game and its version |
| `port`, `pid` | This copy's port and process id, to tell copies apart |
| `day_ticks` | World clock ticks in one in-game day (see `clock`) |

### `state`

The whole state: an object with every field below, or `null` once no game is
loaded (back at the title, or the game was closed). The first state after
connecting, and the first after a `null`, is always a full `state`.

### `change`

Only what changed since the previous message, applied to the client's copy:

- **List fields** (`flags`, `values`, `records`, `person_maps`, `routines`): an
  object of changed entries keyed by index, e.g.
  `{"flags":{"140":4096},"records":{"46":"00…"}}`. Entries not named are
  unchanged.
- **Every other field**: its whole new value.

Fields that did not change are left out; a message with nothing changed is
not sent.

### State fields

All numbers are integers. Character numbers index `records`, `person_maps` and
`routines`.

| Field | Type | Meaning |
|---|---|---|
| `flags` | `[u32]` | The event flags as 32-bit words: flag `n` is bit `n % 32` of word `n / 32` |
| `values` | `[u32]` | The global script values (`value[N]`), by number |
| `party` | `[u16; 5]` | The party's character numbers |
| `current_character` | `u16` | The character being played |
| `map` | `u32` or `null` | The map on screen |
| `clock` | `i32` | The world clock, in ticks; one day is `hello.day_ticks` |
| `records` | `[string]` | Each character's first 0x84 record bytes as lowercase hex (264 characters), by character number |
| `person_maps` | `[u16]` | Each character's current map, by character number |
| `routines` | `[u16]` | Each character's current routine (schedule list), by character number |
| `inventory` | `[[item, quantity, flags]]` | The current character's items |
| `actors` | `[[character, x, z, enemy]]` | Characters drawn on the current map, at world `x, z` (rounded); `enemy` is 1 for a field enemy (gone once beaten), else 0 |
| `landscape` | `[[flags, x, z]]` | The current map's landscape groups in file order, as the field holds them now: the group's flags (bit `0x8000` set: switched off) and its origin `x, z` |
| `battle` | `[[character, variant, team, hp, max, mark]]` | The battle's fighters, empty outside battle. `variant` is the enemy variant; fighters on the controlled character's `team` are allies; `mark` is 1 for the controlled character, 2 for their target, else 0. A fighter not set up yet shows the HP setup will give it |
| `camera` | `[right_x, right_z, forward_x, forward_z]` or `null` | The field camera's axes on the ground: the direction that points right on screen and the one it looks along (up on screen for a map seen from above), each a unit vector times 1000. `null` before the first camera frame |

Known record bytes:

| Offset | Meaning |
|---|---|
| `0x10` | Bit `0x10`: recruited |
| `0x25` | Level |
| `0x55` | Guild |
| `0x57` | Guild rank |

## Pictures and data: `GET /art/...`

Drawn from the loaded disc on first request, by a worker thread of its own;
nothing is stored outside the disc. Answers `404 Not Found` with no disc
loaded, for an unknown path, or when the request cannot be drawn (allow up to
20 seconds for the first one). PNGs are drawn at 2 pixels per camp plane unit.

Requests marked *record* use that character's record from the latest state, so
they answer only while a stream is connected and a game is loaded.

| Path | Type | Content |
|---|---|---|
| `index.json` | JSON | What the generic paths can draw, see below |
| `paf/ARCHIVE/MEMBER[/OPTION...].png` | PNG | Any member of an interface PAF archive, see below |
| `window/WINDOW/VARIANT[/plates-N].png` | PNG | Camp window `WINDOW` in `VARIANT`, settled and empty; with `plates-N`, only its first `N` plates |
| `names.json` | JSON | Names from the disc, see below |
| `font.png`, `font.json` | PNG, JSON | The disc font's glyphs for page text, see below. `404` for a fixed-pitch font |
| `portrait/N.png` | PNG | Character `N`'s camp face and name (*record*) |
| `map/N.png` | PNG | Map `N`'s name plate, as shown on entering it |
| `floor/N.json` | JSON | Map `N`'s floor and walls, see below |
| `card/N/VARIANT/DOWN.png` | PNG | A fighter's camp party card with an empty HP gauge, no HP number and no Left/EXP. `N` below 1000 is a character (*record*; `VARIANT` 0), 1000 and up a monster with its enemy variant; `DOWN` 1 draws it defeated |
| `gauge-base.png` | PNG | The card's HP gauge, empty |
| `gauge.png` | PNG | The gauge's fill alone |
| `hp/HP/MAX.png` | PNG | `HP/MAX` in the card's digits. Up to 9999/9999 it fills the `hp.json` area exactly; longer numbers run on to the right at the same height |
| `hp.json` | JSON | Where the card's HP pieces sit, see below |

### `index.json` and `paf/...`

```json
{"paf":{"5":{"2":1,"18":1,…,"750":41,…},"6":{"1":1,"2":1,"3":6,…},"8":{…}}}
```

`paf` lists the members each served archive holds, with their length in
frames: archive 5 (the camp menu
and camp map), 6 (message windows) and 8 (camp cards and windows), each drawn
with the 2-D texture pages the game binds for it. A member is drawn as it
stands at frame 0, cut to what it draws, unless options (each its own path
segment) say otherwise:

| Option | Effect |
|---|---|
| `frame-N` | The member at frame `N` |
| `end` | The member at its last frame |
| `at-ANIM-N` | Animation member `ANIM` replayed onto it at frame `N` |
| `play-A,B` | Animation members played in turn, each until it rests |
| `hide-I,J` | Objects `I`, `J` left out |
| `only-I,J` | Only objects `I`, `J` |
| `show-I,J` | Objects `I`, `J` shown although authored hidden |
| `join` | Two turned panels joined where they overlap, as the camp joins its back |
| `common` | Cut to the rows every piece covers |
| `area-X0,Y0,X1,Y1` | Cut to that plane area (frames of one animation then line up) |
| `opaque` | Drawn over black instead of transparent |

The page's own pictures, for example:

| Picture | Path |
|---|---|
| Camp menu back | `paf/5/18/hide-2,3/join/common/opaque.png` |
| Camp menu tab 0–5, resting | `paf/5/20/play-32/hide-2,3.png` (tabs 1–5: members 22–30) |
| Camp menu tab 0–5, focused | `paf/5/20/play-32,36/hide-2,3.png` |
| Message box parchment | `paf/6/1/end/only-0.png` |
| Camp map sub goal | `paf/5/746/at-750-F/area--16,-16,16,16.png` (`F` 0 up, looping) |
| Party selector frame | `window/13/9/plates-2.png` |

### `names.json`

```json
{"build":"usa","characters":["…"],"items":["…"],"missions":["…"],"enemies":{"1001:0":"…"}}
```

`build` is `usa` or `japan`. `characters` and `items` are indexed by number;
`enemies` is keyed `number:variant` (a variant missing here uses variant 0's
name, as in battle).

### `font.json`

```json
{"cell":32,"columns":16,"rows":12,"glyphs":{"A":[33,22]}}
```

`font.png` is a grid of `cell`-pixel cells, `columns` across and `rows` down.
Each glyph is `[index, advance]`: cell `index` (left to right, top to bottom)
and its advance in pixels of the cell. Page text draws each glyph at half
width.

### `floor/N.json`

```json
{"groups":[{"kind":0,"id":2,"origin":[x,z],"off":false,"triangles":[…],"exits":[…],"events":[…],"edges":[…]}],"objects":{"NAME":[x,z]}}
```

One entry per landscape group, in file order (the same order as the state's
`landscape`). World units, rounded.

| Field | Meaning |
|---|---|
| `kind` | The group's flags & 7: 0 is walkable floor; others are event, camera and zone groups |
| `id` | The group's id |
| `origin` | Where the group sits at rest; the state's `landscape` has where it is now |
| `off` | Switched off at rest |
| `triangles` | 7 numbers per triangle: three corners as `x, z` and their mean height, relative to `origin` |
| `exits` | Per triangle, its exit byte: 0 none, 1–100 takes the player through that exit, 101 and up only preloads exit `N − 100`. Empty when the group has none |
| `events` | Per triangle on event groups, the three script lanes (bytes 8–10, one byte each, low byte first) a step there starts. Empty when the group has none |
| `edges` | Wall lines, 4 numbers each: `x, z` of both ends, relative to `origin` |

`objects` maps each placed scene object's name to its world `x, z`.

### `hp.json`

```json
{"card":[-428,0,-19,113],"hp":[-329,49,-190,76],"fill":[-329,-190]}
```

Camp plane units. `card` is the card's rectangle (`left, top, right, bottom`),
`hp` where the gauge and number pictures sit on it (they fill this rectangle),
and `fill` the gauge fill's left and right: show HP as the fill clipped at
`left + HP / MAX × (right − left)`.

## Serving a web page

Any other path serves a file from a folder named `app` beside the game
executable, so a browser app placed there can be opened at
`http://127.0.0.1:PORT/`.

`/` is `index.html`. Other paths are at most three segments of letters, digits,
`-` and `_`, the last with one of the extensions `html css js json png webp svg
woff2 ico txt`; anything else is `404`. Files are at most 16 MiB. A page served
this way reads the stream as `new EventSource("feed")` and pictures as
`art/...`.
