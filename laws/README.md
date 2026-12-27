# Laws, kinds and things as data

These files are read by the crate `we-laws` (DECISIONS.md 72 to 74). The code is only a general kernel: what burns, falls or
flows stands here, not in Rust.

| File | What it holds |
|---|---|
| `library.json` | 587 formulas with units, ranges, sources and worked examples; 34 aliases that call a kept formula; 19 groups of formulas for one quantity, each with the preferred one |
| `book.json` | the constants of the world, cycles, words, kinds, reactions, 20 laws, carriers and tests on kinds |
| `things.json` | five things made only of data: a camp fire, a charge, a dam, a stone from space, a device that breaks a planet |

A charge is only an amount of energy in joules.

## Where they come from

`library.json` is the finished library of 27 December 2026, put together from 26 checked files. `book.json` and
`things.json` come from the third prototype of the kernel. The book has four words more than the prototype, because its
motions need them: `vy`, `turned`, `spin` and `I`.

## How they are used

They are read when a command runs, not built into the binary. They are not in the data stamp of a save, so an edit
here needs no build and makes no save unreadable. The worlds of the game do not read them yet.

`we laws check`, `calc`, `run` and `why` look for them in this directory of the repository from which the binary was built.
`--laws-dir DIR` names another place. A missing file is an error; nothing takes its place.

## How to check a changed file

From the root of the repository:

    we laws check laws/library.json laws/book.json laws/things.json --laws-dir laws

Each row gets a verdict: ok, or what is wrong with it. The units, the balances and all worked examples are checked.
An example of an alias that lies outside the range of the kept formula is told as a note: it was not run.
Exit code 0 means no fault, 1 means a fault. `cargo test -p we-laws` runs the same check and more.

## How to see things act

`we laws run FILE --for TIME` places the things of a file in a small world of their own and tells what happens to them.
`we laws why THING LAW` tells why a law does or does not act on a thing, with every word that is lacking.

Of the five things here only the dam can be placed yet: `we laws why dam river` tells where its water flows. The other
four send something, and that comes with a later part; the answer names what is missing. A small thing to begin with is one
that only holds and passes on heat. Save this as `pan.json`:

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

## Something new

To try something new, leave these files alone and write a file of your own:

    we laws check my_thing.json

`we laws check --help` shows one that works. A row may repeat a shipped one word for word. A different row with the
same id is refused, so choose another id. Only `world`, `cycles` and `law_of_heat` may be changed by a later file, and
the answer says so.
