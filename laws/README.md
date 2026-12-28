# Laws, kinds and things as data

**To write something new, read [GUIDE.md](GUIDE.md).** It tells every key, what a law can read and do, and what each refusal means.

These files are read by the crate `we-laws` (DECISIONS.md 72 to 75, for matter from 108 on). The code is only a general kernel: what burns, falls or
flows stands here, not in Rust.

| File | What it holds |
|---|---|
| `library.json` | 592 formulas with units, ranges, sources and worked examples; 34 aliases that call a kept formula; 19 groups of formulas for one quantity, each with the preferred one |
| `book.json` | the constants of the world and the cycles (the Earth preset, see below), words, 27 kinds, 32 reactions, 46 laws, carriers and two tests on kinds |
| `things.json` | five things made only of data: a camp fire, a charge, a dam, a stone from space, a device that breaks a planet. Their air and the planet are examples of Earth |
| `house.json` | one more thing made only of data: `hearth_house`, a room with walls, a hearth and a chimney. Its air is that of Earth, as an example |
| `hearths.json` | the same house with three hearths: `stove` (the one of `house.json`), `range` and `open_hearth`, which send part of the heat up the chimney |
| `matter.json` | pieces of matter: `body`, `joint`, `strip`, `loaf`, `log` and `warm_stone` as samples, in air of Earth as an example, `lump`, the pattern by which the engine runs every piece, and `fire`, the pattern of a fire with any number of pieces in it |

A charge is only an amount of energy in joules.

## Whose numbers these are

`world` and `cycles` in `book.json` are the **Earth preset**: gravity, air, radius, day and year of Earth. They stand only there. A scenario
on another planet gives its own in a file of its own, which takes the place of the preset number by number:

    {"world": {"g": "3.71 m s^-2", "T_air": "210 K", "p_air": "610 Pa"}, "cycles": {"day": "88775 s"}}

What it does not name stays that of Earth, so name all that belong to the planet; section 8 of [GUIDE.md](GUIDE.md) lists them and shows
a whole file. The answer says under `changed` what was replaced.

In `things.json` every node `here` holds the air of Earth (77 % nitrogen, 23 % oxygen by mass), and the planet of `breaker` has the mass and
the radius of Earth. They are examples, not rules: a thing on another planet names the gases of that planet.

A formula in `library.json` takes what belongs to a planet as an input: gravity, rotation, molar mass and heat capacity of the air.
Constants that are left are constants of nature, units, or the reference at which something was measured. A formula that was only measured
on Earth says so under `valid`.

## Where they come from

`library.json` is the finished library of 27 December 2026, put together from 26 checked files, and five formulas `matter.*`, added by hand on 28 December 2026. `book.json` and
`things.json` come from the third prototype of the kernel. The book has four words more than the prototype, because its
motions need them: `vy`, `turned`, `spin` and `I`. The kinds, words, reactions and laws of matter and of its burning were added on 28 December 2026.
Their rates are estimates; what nobody has checked against a source is marked [unverified].

## How they are used

They are read when a command runs, not built into the binary. They are not in the data stamp of a save, so an edit
here needs no build and makes no save unreadable. `we new` describes `library.json`, `book.json` and `matter.json` to the new world, which keeps
their texts; so an edit here reaches only worlds that are made after it.

`we laws check`, `calc`, `run` and `why` look for those that they need in this directory of the repository from which the binary was built.
`--laws-dir DIR` names another place. A missing file is an error; nothing takes its place.

## How to check a changed file

From the root of the repository:

    we laws check laws/library.json laws/book.json laws/things.json laws/matter.json --laws-dir laws

Each row gets a verdict: ok, or what is wrong with it. The units, the balances and all worked examples are checked.
An example of an alias that lies outside the range of the kept formula is told as a note: it was not run.
Exit code 0 means no fault, 1 means a fault. `cargo test -p we-laws` runs the same check and more.

## How to see things act

`we laws run FILE --for TIME` places the things of a file in a small world of their own and tells what happens to them.
`we laws why THING LAW` tells why a law does or does not act on a thing, with every word that is lacking.

The five things here are examples, and all of them can be placed: `we laws why dam river` tells where the water of the dam flows.
The other four also send something, such as light or heat rays. A small thing to begin with is one that only holds and passes on
heat. Save this as `pan.json`:

    {
      "hot_pan": {
        "nodes": {
          "pan": {"stuff": {"iron": "1 kg"}, "T": "450 K", "par": {"lid": "0.1 m^2"}},
          "kitchen": {"outside": true, "stuff": {"nitrogen": "1e6 kg"}}
        },
        "links": [{"a": "pan", "b": "kitchen", "par": {"draught": "2 W K^-1"}}]
      }
    }

Then ask what happens, and why the pan sends no heat rays:

    we laws run pan.json --for 10m --at 1m
    we laws why hot_pan radiate --file pan.json

The first answer says that the pan wakes the law `carried.by.air`, and that it has about 412 K after 1 minute and 299 K
after 10. `books` must say `"close": true`: not a grain was lost or made. `gaps` lists what the laws could not tell.
The second answer lists `l.view`, the share of the view, as the only word that is lacking. Put `"view": "1"` into the
`par` of the link, and the law acts.

A time is a number and `ms`, `s`, `m` or `min` (minutes), `h`, `d` or `y` (365 days). `--at` may be given several times.
`we laws run --help` shows an example with a law of its own and an event.

What is sent can be watched from any distance, without a node that hears it. Put the shipped camp fire into a file of its own and ask:

    we laws run fire.json --for 20m --seen-from 3m --seen-from 1km

`seen` lists what of the light and the heat rays is felt 3 m and 1 km away, after how many ms it gets there, and whether it is too
faint to be felt. A distance is a number and `mm`, `cm`, `m` or `km`.

## The house with a hearth

`house.json` stands in a file of its own and is not among the shipped things: name it to run it.

    we laws run laws/house.json --for 2h --at 30m --at 1h

At 278.15 K outside the 5 kg of wood are gone after about 29 minutes. The room, 283.15 K at the start, has 300.35 K after 30 minutes and
298.51 K after 1 hour, and then cools toward the air outside. `crates/we-laws/tests/run_house.rs` compares this with numbers worked out apart from the kernel.

* Chosen numbers (estimate), not measured ones: the conductances (`draught`), the chimney (`opening`), the mass of the walls (4000 kg of soil)
  and the stone in the bed (0.5 kg of rock, for ash and hearth floor). Without the stone the last crumb of wood is all that holds heat in the bed, and
  at some temperatures outside the kernel tells the gap `too fast` at the end of the fire.
* Left out: loads on the house, moist wood, smoke in the room, refilling, and the air of the room as food of the fire. The fire takes its air from outside.

## Three hearths

`hearths.json` holds the house of `house.json` three times. Only the links of the bed differ. `stove` is `hearth_house` as it stands. In the other two
the bed also sees the sky through the chimney: a `view` on the link from the bed to the outside. The two views add up to 1.

| Thing | bed to room: `draught`, `view` | bed to outside: `draught`, `view` | Share of the heat that reaches the room |
|---|---|---|---|
| `stove` | 20 W/K, 1 | 10 W/K, none | 0.70 |
| `range` | 8 W/K, 0.51 | 10 W/K, 0.49 | 0.40 |
| `open_hearth` | 5 W/K, 0.38 | 10 W/K, 0.62 | 0.30 |

All these draughts and views are chosen numbers (estimate): those of `range` and `open_hearth` were sought so that the shares 0.40 and 0.30 come out.
The share is no number of the file. It was found with 5 kg of moist wood (4.1667 kg dry, 0.8333 kg water) in a log house (10.055 MJ/K,
116.37 W/K, 273.15 K outside, 287.15 K inside): how much warmer the room is after 30 minutes than without wood, times 10.055 MJ/K, over 68.25 MJ.
Another load, another bed or another house gives a somewhat different share. `crates/we-laws/tests/run_give_at.rs` checks the three.

The share of an open hearth leaves out the cold air that a fire draws through the room, for which there is no law yet; with it, less heat would stay.

## Pieces of matter

`matter.json` is among the files that `check` reads; `run` and `why` need its name:

    we laws run laws/matter.json --for 3h --at 1h
    we laws why warm_stone water.dries --file laws/matter.json

A piece is one node with its kinds in kg, its temperature and a few numbers of its shape. The same laws cool, freeze, wet, dry and rot a dead body, a joint, a loaf and a log, and the same laws burn them. Section 15 of [GUIDE.md](GUIDE.md)
tells the words and the known limits. By hand, `warm_stone` goes from 37 C to about 28.0 C in 1 hour and 19.7 C in 3 hours, in air of 15 C. `lump` has no numbers of the air: a host tells them, and without a host only `water.freezes` acts there.

`fire` is 4 kg of sticks, lit, in a space of gas of its own with the air of Earth around it: after 30 minutes 0.42 kg of char glow, after 2 hours 0.032 kg of ash are left. Fuel, body, loaf and hide are the same sort of piece there. The words, what comes out
and the known faults stand under "Fire" in section 15 of the guide.

The tag `burnable` in `book.json` and the list `fire.burnable` in `crates/we-contracts/data/makeup.json` name the same kinds; nothing compares them, so change both together.

## What travels

A carrier is something that is sent and arrives later: rays, a sound, a smell. Its row under `carriers` has

* `sends`: the names of what is sent, with units; `within` gives the range in which the row is true;
* `speed` in m/s, and `feel`: what is felt at the hearer. Both may use what is sent, the distance `r`, the way `dx`, `dy`, `dz` from
  sender to hearer, constants of the row (`num`) and of the world;
* `reads`: other words that both may use, with units. `a.` is the sender, `b.` the hearer, `m.` the first outside node that a link joins
  to the hearer, else to the sender, such as the air around them with its wind;
* `least`: what is weaker is not felt. `joins: "max"`: of several signals the strongest counts, not the sum.

A law sends with `{"send": "<carrier>", "with": {...}}` and hears with `a.gets.<carrier>.<felt>`. Sender and hearer need a place: `x`, `y`
and `z`, each as a state or a number. What cannot be told stands in the answer under `gaps`:

| Text | What to do |
|---|---|
| `reads w.day, which runs with time; send it as a value` (a fault of the row) | put the word into `sends` and let the law send it |
| a note that `pass` acts only between rooms | nothing; rooms are not in this build yet, and until then nothing is held back |
| `... has no x, z, so nothing can come from ... to ...` | give the node a place |
| `reads b.ux, which ... has not` | give the node that word |
| `...: E = 1e+30 is outside 1..1.6e+18` | the carrier is not true for so much; choose another one |

## Something new

To try something new, leave these files alone and write a file of your own:

    we laws check my_thing.json

`we laws check --help` shows one that works, and [GUIDE.md](GUIDE.md) tells the rest. A row may repeat a shipped one word for word. A different row with the
same id is refused, so choose another id. Only `world`, `cycles` and `law_of_heat` may be changed by a later file, and
the answer says so.
