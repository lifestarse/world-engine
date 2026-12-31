# How to describe new things, kinds and laws

This guide is for whoever writes files for the crate `we-laws`, a person or an AI. It is enough on its own: the code need not be
read. `crates/we-laws/tests/guide.rs` takes the examples, tables and numbers out of this text and checks them against the kernel.

The kernel knows no thing, no kind and no law by name. It knows amounts, units, laws that move amounts, and time. Everything else
stands in files such as yours. Three rules hold everywhere:

1. **Nothing comes from nothing.** Energy and kinds only move from a giver to a taker, or turn into each other by a reaction that balances.
2. **Nothing is wrong in silence.** What is wrong is refused with a reason. What the laws cannot tell is a *gap* in the answer, never a guess.
3. **Nothing is ignored.** A key, a word or a kind that is not known is a fault.

A charge is only an amount of energy in joules under `energy`. What one is made of is nothing for these files.

## 1. How to work

Write one file, check it, run it, and ask why where nothing happens:

    we laws check my.json
    we laws run my.json --for 2m --at 30s --at 1m --seen-from 10m
    we laws why my_thing some.law --file my.json
    we laws calc heat.radiation_exchange

Your file is put on top of the shipped ones (`library.json`, `book.json`, `things.json`), so all their words, kinds, laws and formulas can be
used. Look there first whether something is there already. `calc` with a formula and no inputs tells which inputs it needs.

* A row that is there already may be repeated word for word. Another row with the same name is refused: choose another name.
* Only `world`, `cycles` and `law_of_heat` may be changed by a later file, and the answer says so under `changed`.
* The shipped `world` and `cycles` are the **Earth preset**. For another planet give its own (8, "Another world").
* The order of files, rows and keys means nothing.
* A reader tells the first fault of a row. When it is mended, check again.

### The forms of a file

A file is JSON. A key given twice in one object is a fault. There are five forms, told apart by their keys:

| Form | What it looks like |
|---|---|
| things | `{"my_pan": {"nodes": {...}, "links": [...]}, ...}`: every value has `nodes` |
| book | an object with keys from the table below |
| bundle | `{"book": {...}, "things": {...}}`; the best form for something new |
| formulas | a list `[{"id": ...}, ...]` |
| library | `{"formulas": [...], "aliases": [...], "groups": [...], "about": ...}` |

The keys of a bundle:

<!-- keys: bundle -->
| Key | What it holds |
|---|---|
| `book` | a book |
| `things`, `thing` | things by name |
| `law` | one law, without a list around it |
| `carrier` | carriers by name |

The keys of a library:

<!-- keys: library -->
| Key | What it holds |
|---|---|
| `formulas`, `aliases` | lists of formulas; an alias is a formula with `same_as` that calls the kept one |
| `groups` | list of groups of formulas for one quantity |
| `about` | text for people |

The keys of a book. All may be left out:

<!-- keys: book -->
| Key | Form | What it holds |
|---|---|---|
| `units` | `{"apple": "one apple"}` | units of your own, with their meaning; letters only |
| `world` | `{"g": "9.80665 m s^-2"}` | constants (the shipped ones are those of Earth), read as `w.g`. `T_air` is the temperature of every node that gives none. A constant takes the place of a constant with the same name and unit inside formulas |
| `cycles` | `{"day": "86400 s"}` | lengths of things that come round; `w.day` is a plain number that goes from 0 to 1 in each round and starts at 0 with the world |
| `words` | `{"lid": ["m^2", "surface that sends heat rays"]}` | every word that a node or link has, with unit and meaning |
| `fields` | `["height"]` | names of energies that hang on a place, such as height; in J. No name may be both a field and a word |
| `paths` | `["air", "rays"]` | the ways by which something goes between two things |
| `motions` | `{"x": {...}}` | which word is the speed of which place (7) |
| `with_mass` | `[{...}]` | which field goes along with moved mass (7) |
| `kinds` | `{"water": {...}}` | what stuff there is (3) |
| `reactions` | `[{"id": ...}]` | what turns into what (4) |
| `laws` | `[{"id": ...}]` | what happens (5) |
| `carriers` | `{"light": {...}}` | what is sent and arrives later (6) |
| `checks` | `[{"id": ...}]` | tests on kinds (3) |
| `law_of_heat` | `true` | `false` lets heat run uphill; leave it alone |
| `shapes` | | not in this build yet |

The smallest file is one thing that lives by the shipped laws:

<!-- file: pan.json -->
```json
{
  "guide_pan": {
    "nodes": {
      "pan": {"stuff": {"iron": "1 kg"}, "T": "450 K"},
      "kitchen": {"outside": true, "stuff": {"nitrogen": "1e6 kg"}}
    },
    "links": [{"a": "pan", "b": "kitchen", "par": {"draught": "2 W K^-1"}}]
  }
}
```

## 2. Numbers, units and formulas

A quantity is a text: a number, a blank, a unit: `"5 kg"`, `"1.2e6 J kg^-1"`. A plain number has no unit; its unit is written `1`.

* Base units: `kg m s A K mol cd person coin bit`. Made of them: `rad sr N J W Pa Hz C V ohm F H T Wb lm lx Bq Gy Sv`.
* No prefixes and no slash: `"3000 m"`, not `"3 km"`; `"m s^-1"`, not `"m/s"`. No minutes or hours: `"3600 s"`. No degrees Celsius: kelvin.

An **expression** is a text too:

| What | How |
|---|---|
| arithmetic | `+ - * / ^ ( )`; `2^-1` and `-a.T` are fine |
| compare | one of `< <= > >=`, one at a time; no `==` and no `a<b<c` |
| join conditions | `and`, `or`, brackets |
| choose | `if(condition, x, y)`, both with one unit |
| one input without unit | `exp ln log10 sin cos tan asin acos atan sinh cosh tanh erf gamma` |
| one input of any unit | `abs sqrt cbrt` |
| two inputs or more of one unit | `min max`; `atan2` takes exactly two |
| the number pi | `pi` |
| a number with a unit | `5 m^2`; the power sign stands at the unit. `(5 m)^2` is the square of 5 m |
| a formula of the library | `mechanics.drag_force(rho=..., Cd=..., A=..., v=...)`: every input by name, none left out |

Units are checked before anything runs: only equal units can be added and compared, and only a plain number goes into `exp`. Divide by a
reference first: `exp(-a.z/w.H_air)`. An exponent of something with a unit must be a constant. `floor` is refused in a running row, because it jumps; so is a formula that uses it.
A comparison is told as a condition; for 1 or 0 write `if(a.T>300 K, 1, 0)`. Limits: 20 000 characters in one text, 100 brackets inside each other, 1000 operations (a let counts in full each time it is used; 20 000 with those of the formulas it calls).

A formula of your own is a row with a source and a worked example. `min` and `max` of an input give the range in which it is true; outside it the answer is a gap.

<!-- file: formula.json -->
```json
[
  {
    "id": "guide.fill_time",
    "science": "hydraulics",
    "title": "Time in which a steady flow fills a vessel",
    "kind": "value",
    "status": "law",
    "expr": "V/Q",
    "in": {
      "V": {"unit": "m^3", "desc": "volume of the vessel", "min": 0},
      "Q": {"unit": "m^3 s^-1", "desc": "volume that flows in each second", "min": 1e-9}
    },
    "out": {"name": "t", "unit": "s"},
    "valid": "a flow that does not change",
    "source": [{"title": "Volume divided by flow, by hand", "year": 2026}],
    "examples": [{"in": {"V": 1, "Q": 0.5}, "out": 2}],
    "used_for": ["this guide"]
  }
]
```

<!-- keys: formula -->
| Key of a formula | What it holds |
|---|---|
| `id`, `title` | name (a dot is usual) and what it gives |
| `science`, `used_for` | text for people; must be there |
| `kind` | `value` or `rate` |
| `status` | `law`, `fit`, `model` or `estimate` |
| `expr` | the expression; every input and constant must stand in it |
| `in` | inputs: `unit`, and if you like `desc`, `min`, `max` |
| `out` | `name` and `unit` |
| `const` | constants: `value` (a number), `unit`, and if you like `source`, `note` |
| `valid` | where it holds, in words |
| `source` | list of `title` and `year`; also `url`, `doi`, `where`, `note` |
| `examples` | list of `in`, `out` and, if 0.02 is not right, `rel_tol`; at least one, and each is worked out |
| `same_as`, `own_expr` | of an alias: the kept formula, and the text it had before |
| `area`, `error`, `as_of`, `changes`, `symbols`, `same_quantity_as`, `join_check`, `aliases`, `params`, `narrowed`, `groups`, `note`, `presets`, `period_values` | for people; not used |

<!-- keys: group -->
| Key of a group | What it holds |
|---|---|
| `quantity` | what all its formulas give |
| `members` | their ids; a formula stands in one group |
| `prefer`, `why` | the one to take, and the reason |

## 3. Kinds: what there is

A kind is stuff that is kept. It never vanishes; a law moves it or a reaction turns it.

<!-- keys: kind -->
| Key of a kind | What it holds |
|---|---|
| `of` | what it consists of: `{"Fe": 1}`. Must be there. The shares of a kind counted in kg add up to 1. Every name goes, not only elements |
| `h` | J kg^-1: what one kg holds at 298.15 K, with its heat of formation. 0 if left out |
| `c_p` | J kg^-1 K^-1: what it takes to warm it. Without it the kind has no temperature |
| `gas`, `M` | `true` for a gas, which then needs `M` in kg mol^-1 |
| `unit` | what it is counted in; kg if left out |
| `kg` | only if it is not counted in kg: what one unit weighs |
| `notice` | how much of it counts as little |
| `tags` | names for a group of kinds, such as `["loose"]`; a law can move all of a tag. `gas` is the tag of all gases. A tag must not have the name of a kind |
| `src`, `source` | where the numbers come from |
| `whole` | not in this build yet |

A kind needs a name without a dot and without a slash that is no word of the book.

**A second phase.** Tables give the heat of melting or boiling `L` at the temperature `T` of the change, but `h` is meant at 298.15 K. If kind 2 gives off `L` when it forms out of kind 1, then

    h2 = h1 - L + (c1 - c2)*(T - 298.15 K)

Ice out of water, with `L` = 333500 J/kg at 273.15 K and `c_p` = 2100 J/(kg K) for ice: -15.866e6 - 333500 + (4181 - 2100)*(273.15 - 298.15) = -16.251525e6 J/kg. Without
the last part ice would give off only 281475 J/kg at 273.15 K, and too much of it would form. If kind 2 takes up `L` when it forms, as steam does, write `+ L`.

The book ships this kind as `frozen_water`.

`checks` of a book are tests on kinds. The two shipped ones compare `h` of what holds C, H, O, N, S with the heat its elements can give: one for up to 0.056 N, where
`fuel.heating_value` was measured, the other for 0.056 to 0.2 N, with the same coefficients carried on. Above that nothing is tested.

The shipped tag `binds_water` stands at the kinds that hold water fast, such as `protein`, `collagen`, `germs`, `starch` and `dry_wood`. The laws of matter (15) read it as `a.kg.binds_water`; a dry kind of your own that soaks up water gets it too. What is dissolved holds water too, each by the number of its particles: `matter.water_activity` counts salt, glucose and lactic acid, for drying, freezing and for the germs alike.

The shipped tag `burnable` stands at the kinds that turn to char and burnable gases in a flame: `dry_wood`, `starch`, `fat`, `protein`, `collagen`, `muscle_fuel`, `lactic_acid`, `germs`, `gut_germs`, `germ_remains`, `gut_remains`. The laws of
fire (15) read it as `a.kg.burnable`. A kind of your own that burns so gets the tag and a reaction driven by `heat.chars`. The host of a world reads the same list from `burnable` in `crates/we-contracts/data/makeup.json`: change both together.

<!-- keys: check -->
| Key of a check | What it holds |
|---|---|
| `id`, `on` | its name; `on` is always `kind` |
| `shares` | the elements it knows; a kind with any other is not tested. Read as `k.C`; also `k.h` and `k.c_p` |
| `num`, `let` | numbers, and values worked out from others |
| `when`, `needs` | if the first holds, the second must hold too |
| `says` | the text if it does not; `%(name)s` puts in a value of `let` |

## 4. Reactions: what turns into what

<!-- file: rust.json -->
```json
{
  "book": {
    "words": {"guide_wet": ["1", "share of the surface that is wet"]},
    "kinds": {
      "guide_rust": {"of": {"Fe": 0.6994, "O": 0.3006}, "h": "-5.16e6 J kg^-1", "c_p": "650 J kg^-1 K^-1"}
    },
    "reactions": [
      {
        "id": "guide rusting",
        "turn": {"iron": -1, "oxygen": -0.4298, "guide_rust": 1.4298},
        "num": {"k": "1e-9 s^-1"},
        "by": ["guide.iron.rusts"]
      }
    ],
    "laws": [
      {
        "id": "guide.iron.rusts",
        "on": ["a", "b", "r"],
        "when": "a.guide_wet>0 and b.kg.oxygen>0 kg",
        "do": [{"turn": "r.k*a.guide_wet*left", "gas": "b"}],
        "status": "estimate"
      }
    ]
  },
  "things": {
    "guide_gate": {
      "nodes": {
        "gate": {"stuff": {"iron": "20 kg"}, "par": {"guide_wet": "0.5"}},
        "yard": {"outside": true, "stuff": {"nitrogen": "0.77e6 kg", "oxygen": "0.23e6 kg"}}
      },
      "links": [{"a": "gate", "b": "yard"}]
    }
  }
}
```

<!-- keys: reaction -->
| Key of a reaction | What it holds |
|---|---|
| `id` | its name |
| `turn` | amounts: below 0 is used up, above 0 is made. Mass and every element must balance to 0.002 |
| `by` | the laws that drive it. Each of them has `r` in `on`, and each law with `r` is named by a reaction |
| `num` | its numbers, read as `r.k` |
| `keeps` | if only some of the shares are kept, their names; mass is always kept |
| `reverse` | `true` if it may run backwards |
| `src`, `source` | where the numbers come from |

The heat it sets free follows from `h` of its kinds. Nobody writes it down; a law reads it as `q`.

`q` is a constant: the heat at 298.15 K. The books use the heat at the temperature `T` at which it really happens, which is `q` + (sum of `c_p` of what is used up - sum of `c_p` of what is
made, each times its amount in `turn`) * (T - 298.15 K). For boiling at 373.15 K that is -2.443e6 + (4181 - 2000)*75 = -2.279e6 J/kg. A law that divides a flow of heat by `q` turns over too
much or too little by that share, here 7 %; put the difference into the law if it matters. In a reaction with `reverse`, `q` keeps the sign that it has forwards, also while it runs back.

## 5. Laws: what happens

<!-- keys: law -->
| Key of a law | What it holds |
|---|---|
| `id` | its name |
| `on` | the letters it speaks of (below) |
| `num` | numbers of its own: `{"film": "500 W m^-2 K^-1"}` |
| `let` | values worked out once and used by name; they may use each other |
| `when` | the condition; without it the law always holds |
| `event` | `true`: it happens once when the condition becomes true |
| `every`, `at` | it happens at dates: each so many s, the first time at `at` (0 s if left out) |
| `do` | what it does: a list of 1 to 16 actions |
| `status` | how much it is worth: `law`, `fit`, `model`, `estimate` or `decided` (a rule that somebody made) |
| `path` | which way it goes, one of `paths`. Needed if energy or a kind goes from one thing to another |
| `makes_work` | by what heat becomes work, such as "steam that expands" |
| `outside` | why something may come from nowhere or go nowhere |
| `instead_of` | laws whose place it takes where it acts itself |
| `source`, `note` | for people |

**Letters.** `a` is a node. With `b` the law acts on every link, `a` and `b` being the ends as the link names them; with `c` only on links that have a third end.
`r` is a reaction. Any other letter is found by a reference of a node: `"on": {"a": "", "o": "a.owner"}`.

**Where it acts.** A law acts wherever every word that it reads is there. Nobody names it in a thing: give the pan a `lid` and its link a `view`, and the law of heat
rays wakes. A word that a law changes must stand under `state`. That is enough where `a` is not outside. Where `a` is outside, the law
sleeps unless it reads or changes something that can change at another node, one that is not outside; a word under `par` cannot change. So a law that only sends, from an outside
`a` over a link, needs a word of the other end that can change, such as `"when": "b.lit>0"`. Else `why` says `no node inside has a part in it that can change`.

**Three sorts of rows:**

| Sort | Key | Amounts | When |
|---|---|---|---|
| running | none | per second: W, kg s^-1, N | as long as `when` holds; near a strict threshold only in part (below) |
| event | `"event": true` | whole: J, kg, N s | at the ms at which `when` becomes true, once. It can happen again after `when` was false |
| dated | `"every": "3600 s"` | whole | at the dates at which `when` holds |

An event whose condition holds from the start happens at once. `every` is at least 0.001 s, and it and `at` may read nothing that changes.

**Near a strict threshold a running row acts only in part.** With `<` or `>` over something that changes, it rises from nothing at the threshold to its whole rate over a thousandth of the size of both sides
together. For `a.T>373.15 K` that is 0.75 K, for `a.T<273.15 K` 0.55 K, for `a.z<50 m` 0.1 m. Beside 0 the band would shrink to nothing, so it has a least width: 1e-4 of the scale of each store that is read and that a running row changes (the scale of a state is its `scale`, 1e-3 if none is given; that of a store of energy is a thousandth of what it holds at first, at least 1 J). If one side is a fixed number other than 0, the least width is no more than a tenth of that number, so the row is whole at 1.1 times a small threshold. If both sides can change, nothing bounds it: give the states a fitting `scale`. Temperatures, clocks and what arrives (`gets`) add nothing to the least width. So a law that holds something at its threshold, as boiling and freezing do, works inside this band all the
time, and there is no gap for it unless it sends something (`unpaid`). `<=` and `>=` switch at once, without a band. If the rate itself goes to 0 at the threshold, as `film*(a.T-r.T_b)` does, write `>=`, or
leave the condition out and write `max(0 K, a.T-r.T_b)`. If such a rate is so fast that it would reach its aim within about a ms, the step is worked out roughly and the gap `too fast` says so; the store still comes to its aim. For the end of a way use an event.

**Near the end of a store** a running row fades too: with x left of a store with the scale s it does x/(x+0.01*s) of its rate. What the same row brings to the store counts against what it takes. `why`
tells it when a row does less than 0.9 of what it says.

### What a law can read

<!-- names -->
| Name | Unit | What it is |
|---|---|---|
| `a.T` | `K` | temperature; only what holds something with `c_p` has one |
| `a.m` | `kg` | mass of all in it |
| `a.C` | `J K^-1` | heat capacity |
| `a.heat` | `J` | its heat |
| `a.gas` | `mol` | all gases in it, in mol |
| `a.gaskg` | `kg` | the same in kg |
| `a.age` | `s` | its age |
| `a.kg.water` | `kg` | how much of a kind is in it; 0 if none |
| `a.kg.gas` | `kg` | how much of a tag |
| `a.height` | `J` | a field; 0 if it has none. It may be below 0 and never runs out (7) |
| `a.lid` | `m^2` | any word of the node |
| `a.gets.light.lux` | `lx` | what arrives now of a carrier (6) |
| `b.T` | `K` | all this for `b`, `c` and letters of your own too |
| `l.draught` | `W K^-1` | any word of the link |
| `l.far` | `m` | distance of `a` and `b`; both need `x`, `y` and `z` |
| `l.age` | `s` | age of the link |
| `w.g` | `m s^-2` | a constant of the world |
| `w.day` | `1` | where in the day it is, 0 to 1 |
| `r.T_b` | `K` | a number of the reaction |
| `left` | `kg` | how much is left of what the reaction uses up and is no gas |
| `q` | `J kg^-1` | heat that the reaction sets free for each unit used up, at 298.15 K (4); below 0 if it takes heat |
| `sum(l.draught*(b.T-a.T))` | `W` | sum over all links at `a`; `b` is the other end there |
| `most(b.T)` | `K` | the largest over all links; `most(b.T, a.T)` also counts the second |
| `least(b.T)` | `K` | the smallest |
| `sum(b.m, b.owner)` | `kg` | over all nodes that name `a` as their `owner` |
| `same(o, b)` | condition | are the two the same node? |
| `known(a.owner)` | condition | does this reference name a node that is there? |

### What a law can do

Ends of a flow are written `a` (the heat of a node, or the node itself for a kind), `a.held` (a store of energy), the name of a carrier (what arrived of it), or `w` (the outside,
which needs `outside`).

**energy** moves joules.

<!-- keys: energy -->
| Key | What it holds |
|---|---|
| `energy` | how much: W in a running row, J in an event |
| `from`, `to` | giver and taker, both needed. From heat to a store needs `makes_work` |

**move** moves a kind. It takes its heat and its motion along.

<!-- keys: move -->
| Key | What it holds |
|---|---|
| `move` | how much, in the unit of the kind |
| `of` | the kind or a tag |
| `from`, `to` | nodes, or `w` |
| `by` | who pays if mass goes up |

**turn** runs the reaction `r`.

<!-- keys: turn -->
| Key | What it holds |
|---|---|
| `turn` | how much is used up, in the unit of `left` |
| `gas` | the node where its gases are taken and left; `a` if left out |

**state** changes a word.

<!-- keys: state -->
| Key | What it holds |
|---|---|
| `state` | the word, such as `a.lit` or `l.opening` |
| `by` | by how much, not to what: `"-a.lit"` in an event makes it 0. An event that would bring the word beyond its `min` or `max` is not done at all, and not cut at the limit; to end at the limit write the difference, such as `"1-l.gate"` |
| `pays` | only for the inertia of a motion: the store that pays for its change |

**push** changes a speed.

<!-- keys: push -->
| Key | What it holds |
|---|---|
| `push` | force in N, or N s in an event; below 0 goes back. For a motion that turns, the torque |
| `along` | the motion; `x` if left out |
| `of` | who is pushed; `a` if left out |
| `by` | the store that pays if the push drives |
| `to` | who takes the heat if it brakes. One of `by` and `to` is needed |
| `against` | a node that is pushed the other way |

**send** sends a signal (6).

<!-- keys: send -->
| Key | What it holds |
|---|---|
| `send` | the carrier |
| `with` | a value for every name under its `sends`, in just that unit, also in a running row |
| `energy`, `from` | only if it carries energy: how much, and out of what |

A law on `a` and `b` that moves something must read a word of the link: what joins them decides how much goes.

**The same flow told twice.** Two laws that move the same thing between the same two nodes with the same word under `path` are refused when the thing is placed, because it would count twice. Links do not
count: two laws over two different links between the same two nodes are refused too. `instead_of` says which one holds, but only where both laws act at the same nodes and the same link. If both flows are real, as
through a hole and over a rim, give one law another path, a new name under `paths`. That is honest only if both really flow at once and neither is the other one told again.

A law that gives way still takes the place of others: with z instead of y and y instead of x only z acts. Laws that take each other's place where they meet are refused when the thing is placed.

## 6. Signals: what is sent and arrives later

A carrier says how something travels and what is felt of it: rays, a sound, a smell.

<!-- keys: carrier -->
| Key of a carrier | What it holds |
|---|---|
| `sends` | what is sent: names with units, `{"P": "W"}`. At least one |
| `speed` | how fast, in m s^-1. Without it nobody can send it |
| `feel` | what is felt: names with expressions. They may use each other. Left out: what is sent is felt. A felt name must differ from every sent one, unless it hands that value on as it is: `{"P": "P"}` |
| `num` | numbers of its own |
| `reads` | words that `speed` and `feel` use, with units: `a.` is the sender, `b.` the hearer, `m.` the first outside node linked to the hearer, else to the sender (the air around, with its wind). Only words of the book, not what the kernel works out (`T`, `m`, `C`, `heat`, `gas`, `age` and the like); give the node a word of its own for that |
| `within` | for a sent name `[lo, hi]`: the range in which the row is true. Outside it nothing arrives, and that is a gap |
| `least` | for a felt name the least that is felt. If one felt value is below its least, all are 0 |
| `carries` | `energy` if it takes joules along |
| `joins` | `max`: of several lasting signals the strongest counts. Left out: they add up |
| `step` | by what share a lasting signal must change to be told anew; 0.1 if left out |
| `adds` | sent names that add up over a group. In this build they only say which sent values are amounts, for the gap `unpaid`; without `adds` every sent value counts as one |
| `pass` | what a link lets through. Only between rooms, which are not in this build yet, so nothing is held back; the check says so in a note |
| `src`, `source` | where the numbers come from |

`speed` and `feel` may use the sent names, `num`, `reads`, the constants `w.`, the distance `r` and the way `dx`, `dy`, `dz` from sender to hearer, all in m. They may not read
a cycle such as `w.day`: let the law send it as a value.

**Who hears.** A node hears a carrier if some law there reads `a.gets.<carrier>.<felt>`. Sender and hearer need `x`, `y` and `z`. No link is needed. A sender does not hear itself, and an
outside node hears nothing.

**When.** After distance divided by speed, rounded up to whole ms, and never in the ms in which it was sent. Where the speed is 0 or less, it never arrives.
The speed must have a value everywhere from 1 mm to the hearer, for example with `max(r, 1 m)` in place of `r`; if it has none at some place on the way, nothing arrives, and that is a gap.

| Who sends | What it is | Who feels it |
|---|---|---|
| a running row | a lasting signal. It begins when the sender is placed or the condition becomes true, and ends when the condition ends. It is told anew when a value or the distance has changed by `step` (10 %) | running rows and events |
| an event or a dated row | a pulse, felt for one instant | only events. A running row does not notice it |

Values that are all 0 are silence: a pulse of them is not sent.

**How old and how fine.** What `a.gets` reads and what `seen` shows is the value that was told last, not the one of this instant. With `step` 0.1 it can be off by 10 %, however weak
it has become, as long as the source changes slowly; only below 1e-9 of the most that it has been is a change counted against that. What a law adds up, compares with a threshold or takes as energy inherits that. While a source grows weaker its hearers feel too much, and may
together take more than was sent. The cure is a smaller `step`, such as 0.01; it costs more steps. A shipped carrier cannot be changed: describe one of your own, and the law that sends it.

**Too weak.** Below `least` nothing is felt, and that is no gap: the energy was sent and stays under way. In `seen` such a signal has `"faint": true`. Section 14 tells `least`,
`within` and `step` of the shipped carriers.

**Energy.** What is sent with `energy` leaves the giver at once and waits under `outside` as `~out.E.under way/<carrier>`. A hearer takes his part with
`{"energy": "a.catch*a.gets.radiant_heat.flux", "from": "radiant_heat", "to": "a"}`. What nobody takes stays there. A law that takes must read how much arrived. More taken than sent is the
gap `overdrawn`.

Several signals can be watched without a hearer: `--seen-from 10m` tells what of each would be felt there and when. Words `a.` are then those of the sender, words `m.` those of the first outside node
linked to the sender. A carrier that reads a direction, a word `b.`, or a word `m.` where the sender has no link to something outside, answers `hangs on ...; put a node there that hears it`.

## 7. Motion and height

The shipped book has the motions `x`, `y`, `z` with the speeds `vx`, `vy`, `vz`, and `turned` with `spin`. A node moves if it has the speed under `state`. Then its place changes by itself; only a `push` changes the speed. Put the
place under `state` too. If it stands under `par`, or nowhere (then it starts at 0), it becomes a state all the same, because the speed changes it.

<!-- file: cart.json -->
```json
{
  "book": {
    "words": {
      "guide_pull": ["N", "force ahead"],
      "guide_food": ["J", "what the puller can still spend"],
      "guide_grip": ["kg s^-1", "friction for each m/s"]
    },
    "laws": [
      {
        "id": "guide.pulls",
        "on": ["a"],
        "when": "a.guide_food>0*a.guide_food",
        "do": [{"push": "a.guide_pull", "along": "x", "by": "a.guide_food"}],
        "status": "decided"
      },
      {
        "id": "guide.rubs",
        "on": ["a"],
        "do": [{"push": "-a.guide_grip*a.vx", "along": "x", "to": "a"}],
        "status": "model"
      }
    ]
  },
  "things": {
    "guide_cart": {
      "nodes": {
        "cart": {
          "stuff": {"iron": "10 kg"},
          "energy": {"guide_food": "1000 J"},
          "par": {"guide_pull": "20 N", "guide_grip": "5 kg s^-1"},
          "state": {"x": "0 m", "vx": "0 m s^-1"}
        }
      }
    }
  }
}
```

Write drive and brake as two rows, as here. In one push only their difference would be paid, and the heat of the brake would be missing. The check tells that as a note only if one part of the push
reads the speed and another does not. It says nothing if no part reads it, as in weight minus a constant friction: friction is always a row of its own with `to`.

**Dry friction** has the same force at every speed, but must not push what rests. Let it fade below a small speed:

<!-- file: slope.json -->
```json
{
  "book": {
    "words": {
      "guide_down": ["m s^-2", "pull along the slope for each kg"],
      "guide_press": ["m s^-2", "press on the ground for each kg"],
      "guide_rough": ["1", "dry friction for each N of press"],
      "guide_creep": ["m s^-1", "speed below which dry friction fades"]
    },
    "laws": [
      {
        "id": "guide.slope.pulls",
        "on": ["a"],
        "when": "a.height>0*a.height",
        "do": [{"push": "a.m*a.guide_down", "along": "x", "by": "a.height"}],
        "status": "law"
      },
      {
        "id": "guide.ground.rubs",
        "on": ["a", "b"],
        "do": [{"push": "-l.guide_rough*a.m*a.guide_press*max(-1, min(1, a.vx/a.guide_creep))", "along": "x", "to": "b"}],
        "status": "model"
      }
    ]
  },
  "things": {
    "guide_slides": {
      "nodes": {
        "sledge": {
          "stuff": {"dry_wood": "10 kg"},
          "energy": {"height": "253.817 J"},
          "par": {"guide_down": "2.53817 m s^-2", "guide_press": "9.47250 m s^-2", "guide_creep": "0.01 m s^-1"},
          "state": {"x": "0 m", "vx": "0 m s^-1"}
        },
        "ground": {"outside": true, "stuff": {"rock": "1e6 kg"}}
      },
      "links": [{"a": "sledge", "b": "ground", "par": {"guide_rough": "0.1"}}]
    },
    "guide_stays": {
      "nodes": {
        "sledge": {
          "stuff": {"dry_wood": "10 kg"},
          "energy": {"height": "253.817 J"},
          "par": {"guide_down": "2.53817 m s^-2", "guide_press": "9.47250 m s^-2", "guide_creep": "0.01 m s^-1"},
          "state": {"x": "0 m", "vx": "0 m s^-1"}
        },
        "ground": {"outside": true, "stuff": {"rock": "1e6 kg"}}
      },
      "links": [{"a": "sledge", "b": "ground", "par": {"guide_rough": "0.4"}}]
    }
  }
}
```

The pull is 25.4 N. The friction can reach 9.5 N on the first slope, so that sledge slides: it goes on until friction has turned all its height into heat, 253.8 J / 9.4725 N = 26.8 m. On the second it can reach
37.9 N, more than the pull, so that sledge is held, but it creeps, at `guide_creep` times pull / greatest friction = 0.0067 m/s. With a smaller `guide_creep` it creeps more slowly, by the
same rule. But if friction alone can change the speed by more than `guide_creep` in one ms (here below about 0.004 m/s), the gap `too fast` can be told: the ms in which the sledge comes to that speed is then worked out
roughly. The speed at which it is held is right all the same.

<!-- numbers: slope.json -->
| At | Node | Word | Value | Within |
|---|---|---|---|---|
| 1 s | `guide_slides.sledge` | `vx` | 1.591 m s^-1 | 0.02 |
| 10 s | `guide_stays.sledge` | `vx` | 0.0067 m s^-1 | 0.0005 |
| 10 s | `guide_stays.sledge` | `x` | 0.067 m | 0.005 |
| 20 s | `guide_slides.sledge` | `vx` | 0 m s^-1 | 0.01 |
| 20 s | `guide_slides.sledge` | `x` | 26.8 m | 0.6 |
| 20 s | `guide_slides.sledge` | `height` | 0 J | 5 |

<!-- keys: motion -->
| Key of a motion | What it holds |
|---|---|
| `speed` | the word for the speed; its unit is that of the place per s |
| `inertia` | `m` for the mass, or a word such as a moment of inertia. Inertia times speed squared is an energy |

<!-- keys: with_mass -->
| Key of a row of with_mass | What it holds |
|---|---|
| `store` | the field, one of `fields` |
| `energy` | J kg^-1 from `a.` to `b.`, from their words and `w.` only: `w.g*(a.z-b.z)` |

So mass that falls warms the place where it lands. Mass that rises needs somebody who pays (`by`); else it stands still with the gap `lift`.

### Height is an account

`height` is no store that runs out. It is an account that starts at the value under `energy`, or at 0, and it may go below 0. The kernel does not know how deep something can fall. So:

* Give `m*g*z` under `energy` at the start if the number itself is to mean something. The kernel does not work it out from `z`.
* A push or a flow that `a.height` pays **goes on for ever**, and only the number falls below 0; that is no gap. Say when it ends: by the place (`a.z>0 m`), by what is left (`a.kg.water>0 kg`), or by
  `a.height>0*a.height` if you gave the start value. Or let a store of your own pay, a word in J: that one runs out.
* The shipped law `fall` pulls everything that has `z` and the state `vz`, while `z` is above 0. Do not write the weight along `z` a second time.
* When a law moves mass between two nodes that both have `z`, the kernel books the height, once: a fall goes out of `height` of the node that gives, into heat of the node that takes; a lift is paid by `by`. Do not write
  the fall out of `a.height` in the law as well, for then it is paid twice.
* **The height of the node that gives cannot pay for a lift.** What is lifted is booked into that very account, so it would pay itself and no number would change. With `"from": "a"` and `"by": "a.height"` mass that rises stands still
  with the gap `lift`, as without `by`; the same holds for `b.height` when the amount is below 0 and the mass comes back from `b`. Name another store, such as a word in J.
* **Give `z` to both nodes or to neither.** If only one of the two has it, nobody can know how deep the mass falls. Then the law does nothing there, not even its other actions: `why` lists the word that is lacking, and `run` tells the gap
  `no word <node> <word>`. This holds for every word of a row of `with_mass`, for the gas that a `turn` gives to another node, and for a node that has `z` for another reason, such as a signal: a fire with `z` needs an air with `z`.
  If neither has it, no height is known there, and the mass moves without one. What a move takes from the outside `w`, or gives to it, has no second node and no height.
* If falling mass shall do work, let the kernel book the fall and take the work out of the heat of the node that takes, in the same law, with `makes_work`, as below. The energy goes through that heat and is counted once: with a share of 0.8 the
  node keeps 0.2 of the fall. The depth is `a.z-b.z`, the same words that the kernel reads; do not write it a second time as a number of the link.

A stone falls 10 m and gets warm where it lands. Water falls 2 m through a wheel, which stores 0.8 of the energy of the fall; the rest is heat:

<!-- file: water.json -->
```json
{
  "book": {
    "words": {
      "guide_flow": ["kg s^-1", "water that runs through the wheel"],
      "guide_wound": ["J", "work that the wheel has stored"]
    },
    "laws": [
      {
        "id": "guide.lands",
        "on": ["a"],
        "event": true,
        "when": "a.z<=0 m and a.vz<0 m s^-1",
        "do": [{"push": "-a.m*a.vz", "along": "z", "to": "a"}],
        "status": "model"
      },
      {
        "id": "guide.wheel.turns",
        "on": ["a", "b"],
        "path": "flow",
        "makes_work": "water that falls on a wheel",
        "when": "a.kg.water>0 kg",
        "let": {"power": "l.guide_flow*w.g*(a.z-b.z)"},
        "do": [
          {"move": "l.guide_flow", "of": "water", "from": "a", "to": "b"},
          {"energy": "0.8*power", "from": "b", "to": "b.guide_wound"}
        ],
        "status": "model"
      }
    ]
  },
  "things": {
    "guide_stone": {
      "nodes": {
        "stone": {"stuff": {"rock": "1 kg"}, "energy": {"height": "98.0665 J"}, "state": {"z": "10 m", "vz": "0 m s^-1"}}
      }
    },
    "guide_mill": {
      "nodes": {
        "pond": {"stuff": {"water": "2000 kg"}, "par": {"z": "2 m"}, "energy": {"height": "39226.6 J"}},
        "wheel": {"stuff": {"water": "100 kg"}, "par": {"z": "0 m"}, "energy": {"guide_wound": "0 J"}}
      },
      "links": [{"a": "pond", "b": "wheel", "par": {"guide_flow": "10 kg s^-1"}}]
    }
  }
}
```

1 kg x 9.80665 x 10 m = 98.0665 J, and 2000 kg x 9.80665 x 2 m = 39226.6 J. The stone lands after 1.43 s, and 98 J warm it by 0.098 K. The pond is empty after 200 s. Of its 39226.6 J the wheel has stored 31381.3 J then, and 7845.3 J warm 2100 kg of water by 0.0009 K.

<!-- numbers: water.json -->
| At | Node | Word | Value | Within |
|---|---|---|---|---|
| 1 s | `guide_stone.stone` | `z` | 5.097 m | 0.02 |
| 1 s | `guide_stone.stone` | `height` | 49.98 J | 0.2 |
| 2 s | `guide_stone.stone` | `vz` | 0 m s^-1 | 0.001 |
| 2 s | `guide_stone.stone` | `height` | 0 J | 0.5 |
| 2 s | `guide_stone.stone` | `T` | 288.248 K | 0.002 |
| 10 s | `guide_mill.pond` | `height` | 37265.3 J | 1 |
| 10 s | `guide_mill.wheel` | `guide_wound` | 1569.1 J | 1 |
| 300 s | `guide_mill.pond` | `height` | 0 J | 40 |
| 300 s | `guide_mill.wheel` | `guide_wound` | 31381.3 J | 40 |
| 300 s | `guide_mill.wheel` | `T` | 288.1509 K | 0.0002 |

## 8. Things

<!-- keys: thing -->
| Key of a thing | What it holds |
|---|---|
| `nodes` | its parts by name, 1 to 200 |
| `links` | list of what joins them |

<!-- keys: node -->
| Key of a node | What it holds |
|---|---|
| `stuff` | kinds and amounts |
| `T` | temperature; `T_air` of the world if left out |
| `energy` | stores of energy in J, such as `{"held": "3e7 J"}` |
| `par` | words that never change. Only the place of something with a speed under `state` changes also from here (7) |
| `state` | words that laws may change: a quantity, or an object (below) |
| `ref` | references: `{"owner": "other_thing.node"}` |
| `outside` | `true`: so large that nothing changes it, such as the air. What it gives and takes is counted all the same |
| `age` | its age at the start, in s |

<!-- keys: link -->
| Key of a link | What it holds |
|---|---|
| `a`, `b` | its ends; which is `a` matters for the laws. `other_thing.node` names a node of another thing that is placed before |
| `c` | a third end, such as the wall through which water goes |
| `par`, `state` | as in a node |

<!-- keys: state value -->
| Key of a state | What it holds |
|---|---|
| `value` | its value at the start |
| `scale` | what counts as little of it, a plain number in its unit; 0.001 if left out. Larger is faster and rougher |
| `min`, `max` | its limits |
| `about` | `true` if it only speaks of something that is kept, such as a number of coins that somebody remembers |

A name of a thing or node has no blanks and none of `. # ~ / > @`. A word stands in one place only: `par`, `state` or `energy`. No word may be called
`T m C heat gas gaskg age far count aboard`, because the kernel works these out.

### Another world

`world` and `cycles` of `book.json` are the Earth preset: the air and the gravity of Earth at sea level, its radius, its day and its year. The laws read them as `w.g`,
`w.p_air` and so on, and hold no number of a planet themselves. A scenario on another planet names the numbers of that planet in its own file. Give all that belong to a planet: `T_air`, `p_air`, `g`,
`rho_air`, `H_air`, `c_air`, `R_planet`, `day`, `year`. **What you do not name stays that of Earth**, and `changed` lists only what you did name. `c` and `G` are the same everywhere; `rho_w` is water.

This is Mars, with a stone let go at 10 m. By hand: carbon dioxide of 610 Pa and 210 K has 610 / (188.9 x 210) = 0.0154 kg/m^3 and thins e-fold in 188.9 x 210 / 3.71 = 10 700 m.

<!-- file: mars.json -->
```json
{
  "book": {
    "world": {
      "T_air": "210 K",
      "p_air": "610 Pa",
      "g": "3.71 m s^-2",
      "rho_air": "0.0154 kg m^-3",
      "H_air": "10700 m",
      "c_air": "227 m s^-1",
      "R_planet": "3.3895e6 m"
    },
    "cycles": {"day": "88775 s", "year": "59355072 s"}
  },
  "things": {
    "guide_mars_stone": {
      "nodes": {
        "stone": {"stuff": {"rock": "1 kg"}, "energy": {"height": "37.1 J"}, "state": {"z": "10 m", "vz": "0 m s^-1"}}
      }
    }
  }
}
```

After 1 s it has fallen 3.71 / 2 = 1.855 m, where on Earth it would be 4.903 m.

<!-- numbers: mars.json -->
| At | Node | Word | Value | Within |
|---|---|---|---|---|
| 1 s | `guide_mars_stone.stone` | `z` | 8.145 m | 0.02 |
| 1 s | `guide_mars_stone.stone` | `vz` | -3.71 m s^-1 | 0.01 |
| 2 s | `guide_mars_stone.stone` | `z` | 2.58 m | 0.02 |
| 2 s | `guide_mars_stone.stone` | `T` | 210 K | 0.002 |

Two things a file must say itself. The air of a place is a node with kinds in it: the nodes `here` of the shipped things hold the air of Earth, 77 % nitrogen and 23 % oxygen, as an example, and so
does the `yard` of section 4. Write the gases of your planet there; without oxygen nothing burns. And a formula takes what belongs to a planet as an input (`g`, the turning `W`, `cp` and `Md`
of the air): hand it `w.g` or a word of the thing. Where a formula was only measured on Earth, its `valid` says so.

## 9. A full example

A hot brass cup cools in a room. While it is hotter than 338.15 K it hums. When it falls below, it clicks once with the 5 J of a spring. An ear 34 m away hears both.
New here: a kind, words, two carriers, a running law that sends, an event that sends energy, a running law and an event that hear.

<!-- file: cup.json -->
```json
{
  "book": {
    "words": {
      "guide_loud": ["1", "how loud it hums, as heard at 1 m"],
      "guide_quiet": ["K", "temperature below which it hums no more"],
      "guide_spring": ["J", "what a wound spring holds"],
      "guide_drum": ["m^2", "surface that takes up sound"],
      "guide_dose": ["s", "loudness heard, added up over time"],
      "guide_heard": ["1", "how many clicks were heard"]
    },
    "kinds": {
      "guide_brass": {"of": {"Cu": 0.65, "Zn": 0.35}, "h": "0 J kg^-1", "c_p": "380 J kg^-1 K^-1"}
    },
    "carriers": {
      "guide_hum": {
        "sends": {"v": "1"},
        "num": {"r1": "1 m"},
        "speed": "340 m s^-1",
        "feel": {"level": "v*(r1/r)^2"},
        "least": {"level": 0.001}
      },
      "guide_click": {
        "sends": {"E": "J"},
        "speed": "340 m s^-1",
        "feel": {"near": "E/(4*pi*r^2)"},
        "carries": "energy"
      }
    },
    "laws": [
      {
        "id": "guide.cup.hums",
        "on": ["a"],
        "when": "a.T>a.guide_quiet",
        "do": [{"send": "guide_hum", "with": {"v": "a.guide_loud"}}],
        "status": "decided"
      },
      {
        "id": "guide.cup.clicks",
        "on": ["a"],
        "event": true,
        "when": "a.T<a.guide_quiet and a.guide_spring>0 J",
        "do": [{"send": "guide_click", "with": {"E": "a.guide_spring"}, "energy": "a.guide_spring", "from": "a.guide_spring"}],
        "status": "decided"
      },
      {
        "id": "guide.ear.listens",
        "on": ["a"],
        "do": [{"state": "a.guide_dose", "by": "a.gets.guide_hum.level"}],
        "status": "decided"
      },
      {
        "id": "guide.ear.hears",
        "on": ["a"],
        "event": true,
        "when": "a.gets.guide_click.near>0 J m^-2",
        "path": "air",
        "do": [
          {"energy": "a.guide_drum*a.gets.guide_click.near", "from": "guide_click", "to": "a"},
          {"state": "a.guide_heard", "by": "1"}
        ],
        "status": "model"
      }
    ]
  },
  "things": {
    "guide_cup": {
      "nodes": {
        "cup": {
          "stuff": {"guide_brass": "2 kg"},
          "T": "388.15 K",
          "energy": {"guide_spring": "5 J"},
          "par": {"guide_loud": "1156", "guide_quiet": "338.15 K", "x": "0 m", "y": "0 m", "z": "0 m"}
        },
        "ear": {
          "stuff": {"guide_brass": "0.1 kg"},
          "par": {"guide_drum": "1 m^2", "x": "34 m", "y": "0 m", "z": "0 m"},
          "state": {"guide_dose": "0 s", "guide_heard": "0"}
        },
        "room": {"outside": true, "stuff": {"nitrogen": "1e6 kg"}}
      },
      "links": [{"a": "cup", "b": "room", "par": {"draught": "7.6 W K^-1"}}]
    }
  }
}
```

    we laws run cup.json --for 2m --at 30s --at 1m --seen-from 10m

By hand: the cup holds 2 x 380 = 760 J/K and loses 7.6 W/K by the shipped law `carried.by.air`, so what it is above the room (288.15 K) falls e-fold in 100 s, from 100 K. It is at
50 K above, 338.15 K, after 100 ln 2 = 69.3 s. Sound needs 100 ms for 34 m. The hum of 1156 is 1156 / 34^2 = 1 at the ear.

<!-- numbers -->
| At | Node | Word | Value | Within |
|---|---|---|---|---|
| 30 s | `guide_cup.cup` | `T` | 362.23 K | 0.5 |
| 30 s | `guide_cup.ear` | `gets.guide_hum.level` | 1 | 0.000001 |
| 60 s | `guide_cup.cup` | `T` | 343.03 K | 0.5 |
| 60 s | `guide_cup.ear` | `guide_dose` | 59.9 s | 0.1 |
| 60 s | `guide_cup.cup` | `guide_spring` | 5 J | 0.000001 |
| 120 s | `guide_cup.cup` | `T` | 318.27 K | 0.5 |
| 120 s | `guide_cup.cup` | `guide_spring` | 0 J | 0.000001 |
| 120 s | `guide_cup.ear` | `gets.guide_hum.level` | 0 | 0.000001 |
| 120 s | `guide_cup.ear` | `guide_dose` | 69.3 s | 1 |
| 120 s | `guide_cup.ear` | `guide_heard` | 1 | 0.000001 |

<!-- events -->
| Event | Node | At | Within |
|---|---|---|---|
| `guide.cup.clicks` | `guide_cup.cup` | 69.3 s | 1 |
| `guide.ear.hears` | `guide_cup.ear` | 69.4 s | 1 |

The click is heard exactly 100 ms after it was sent. There are no gaps and the books close. The ear took 5 J / (4 pi 34^2 m^2) x 1 m^2 = 0.00034 J, so 4.99966 J stay under
`~out.E.under way/guide_click`. Seen from 10 m, the hum at 60 s is 11.56 and takes 30 ms (29.4, rounded up).

`we laws why guide_cup radiate --file cup.json` says why the cup sends no heat rays: it lacks `a.lid` and `l.view`.

## 10. How to read the answer

`run` gives `wakes` (which laws act on each thing, and which events happen at once), `nearly` (below), `states`, `events`, `gaps`, `outside`, `books` and, if asked, `seen`. `books` must say `"close": true`. If a law is missing under
`wakes`, ask `why`: it lists for each place where the letters fit every word that is lacking, with unit and meaning, or another reason under `because`.
If the law acts there, `because` says why its condition cannot be worked out now, or why it does nothing or only a part of what it says, if that is so. If the letters fit nowhere,
`hint` says what the law needs, such as a link.

**A law that lacks one word sleeps, and that is no gap.** So first look under `wakes` for every law that you count on, also the shipped ones: without `cg1` a lit pile does not burn, without `opening`
water does not boil. Section 14 lists the shipped laws with all their words. `nearly` lists the laws that lack exactly one word at a place where they read another one that is there, with its unit and meaning: perhaps you forgot it, perhaps the
law is not meant. `why` gives the places with the fewest lacking words first.

Units are told in base units: `kg m^2 s^-2` is J, `kg s^-3` is W m^-2, `m^-2 cd` is lx.

One lacking word is a gap: a law that has all else and would move mass between two nodes, of which only one has the word that counts what goes along, such as `z` (7). It is told as soon as the thing is placed, also when the condition of the law
does not hold yet. `why` lists the word.

An event with `"done": false` was due and could not happen; a gap says why.

A gap has a place (`at`), a `sort` and a `text`. It is told once, with the first instant (`at_ms`). The law does nothing there while it lasts, but for `unpaid`, `too fast`, `budget`, `unbounded` and
`overdrawn`, where it goes on. A running row that is stopped, or of which a sent value has no number, sends nothing either: who hears it hears it end.

| Sort | What it means | What to do |
|---|---|---|
| `range ...` | a formula or a carrier was asked outside the range in which it is true. Of a carrier it names the sender, or the sender and the hearer | another formula, or a condition that keeps the law inside |
| `math` | a division by zero, a root of something below 0 | guard it: `max(x, ...)`, or a condition |
| `uphill` | heat would run from cold to hot without enough work | turn giver and taker about, or let a store pay |
| `backwards` | the reaction would run back | `"reverse": true`, or a condition |
| `motion` | a push that only heat pays would drive | name a store under `by` |
| `lift` | mass goes up and nobody pays, or `by` is the `height` of the node that gives, which would pay itself | `by` in the move, with another store |
| `no word <node> <word>` of a law | the law would move mass between two nodes, and this one lacks a word that the other has, such as `z`. So nobody can know what the mass takes along, and it does not move | give the node the word, or take it from the other node too |
| `inertia` | an inertia would not stay above 0, or something without mass is pushed | a condition |
| `not done` | an event wanted more than there is, would bring a state above its `max` or below its `min`, or read what has no value | ask in `when` whether there is enough; for a limit write the difference to it |
| `stuck` | even the shortest step gives no result, for example because something grows more than about thirtyfold in 1 ms (its rate rises by more than about 3400 s^-1 times what it gains); everything that is stepped together with it stands still for that step. A slow row that lifts itself over its own strict threshold is no such case: it goes on | look for a rate that is far too large |
| `too fast` | something grows by more than about 40 % in the shortest step (1 ms; 1 s after `budget`), or a row that has just passed its own strict threshold changes a store by more in that step than the error allows, or a store is brought to its aim so fast (a rate of more than about 1700 s^-1 times what is left) that the shortest step would throw it past the aim and over a threshold (strict or not, also that of an event or of an `if`), to the end of something that a reaction eats, to where a reaction would have to run backwards, or to where a function such as `max` cuts the rate off (also if the rate is even until then; but a push that only ends because its payer is empty is no gap), or to where the rate turns round after it was even, as dry friction does; the law goes on, but the amount is rough | look for a rate that is far too large, or write what limits the growth; if only the first ms after a threshold is meant, nothing need be done |
| `budget` | too many steps in one day; what follows is rougher | look for a law that switches on and off, or a rate far too large |
| `unbounded` | a rate by the clock cannot be bounded (`tan`, `gamma`); or a condition could not be proved over a whole step (`gamma`, `tan`, or a very fast to and fro), and the rest of the step was only looked at in 16 places, so a short change may have been missed. The law goes on working | write it otherwise, with fewer fast changes |
| `no place <node>`, `no word <node> <word>` of a carrier | sender or hearer lacks `x`, `y`, `z` or a word of `reads`. Each that is lacking is told by itself. `no word <from> <to> <word>`: neither has a link to something outside | give the node the word, or link it |
| `distance <from> <to>` | the distance is no finite number | look at the places |
| `overdrawn` | more energy was taken from a carrier than was sent | either the hearers together have more surface than there is around the sender; or the source grows weaker and they still feel the value told last: a smaller `step` (6) |
| `unpaid` | a running row says more than it sends: it acts only in part, because it stands near a strict threshold (`<`, `>`), near the end of a store or near 0 K, and what it says is more than a tenth too high. It is told as long as somebody feels the signal, also when that is weak | let what is sent and its energy both hang on what is left, over a wide range, such as `10 W*min(1, a.held/20 J)`; a strict condition is no cure, the row can hover at it |
| `endless` | one signal sets off more than 1000 events | look for events that set each other off |

If more than 100000 signals are on their way, the run ends with an error. Look for three or more nodes that answer each other's pulses: the pulses double at every hop. Let an answer need something that
is used up, or count the answers in a state.

If the run ends with `... is not taken, by a fault of the kernel and not of the laws`, a step came out as none may: a number that is not finite, a store beyond its limits, books that do not close, or a condition
that changed unseen. The world stands as before that step. The kernel must be mended, not your description; send the files with the text of the error.

## 11. What is refused, and what to do

The first cell is a file in short. `file` is a whole file. Before the others stands what the row is, and what is left out is filled in so: `law` is an event on `a` that adds 1 to `a.lit`; `do` is the one action of
an event on `a` and `b` with `"when": "l.touch>0"` and `"path": "touch"`; `carrier` sends `P` in W at 340 m s^-1; `kind` consists of `{"rock": 1}`; `reaction` is driven by a law that turns it; `node` is the
only node of a thing; `link` joins the nodes `p` and `q`.

<!-- refused -->
| Input | Reason that is told | What to do |
|---|---|---|
| `file {"smoke": {}}` | `no file of things either, because "smoke" has no nodes` | give every thing its `nodes`, or put the rows under a key of a book |
| `file {"kinds": {}, "smoke": {}}` | `the kernel does not know "smoke"; it knows` | use one of the keys it names; put things into a bundle |
| `file {"words": {"x": ["1", "how odd it is"]}}` | `with other content; choose another id` | choose another name, or repeat the row word for word |
| `file {"words": {"T": ["K", "warmth"]}}` | `"T" is worked out by the kernel; choose another word` | another name |
| `file {"words": {"guide_odd": "1"}}` | `must be [unit, meaning], two texts` | write both |
| `file {"words": {"height": ["m", "how high"]}}` | `is also among the "fields" of the book; choose another name` | another name |
| `file {"words": {"time_rate": ["J", "pace"]}}` | `is how fast time runs, a plain number; its unit must be 1` | the unit 1 |
| `file {"cycles": {"guide_beat": "0.0005 s"}}` | `must be a whole number of ms above 0` | a whole number of ms |
| `file {"with_mass": [{"store": "guide_depth", "energy": "1 J kg^-1"}]}` | `"guide_depth" is not among the "fields" of the book` | add it to `fields` |
| `file {"motions": {"width": {"speed": "vx", "inertia": "m"}}}` | `is already the speed of` | give each motion a speed of its own |
| `node {"par": {"top": "3 km"}}` | `unknown unit "km" in "km" (SI only, no prefixes, no slash)` | `3000 m` |
| `node {"par": {"top": "high"}}` | `"high" is not a number with a unit; a text belongs in ref` | a number; or a reference under `ref` |
| `node {"par": {"top": "3 kg"}}` | `top is kg, the book says m` | the unit of the word |
| `law {"when": "a.lit == 1"}` | `compare with one of < <= > >= ; for "is the same" use same(a,b)` | `a.lit>0.5`; for nodes `same(a, b)` |
| `law {"when": "0<a.lit<1"}` | `cannot read "0<a.lit<1"` | two comparisons with `and` |
| `law {"when": "a.T>5 m"}` | `compares K with m` | look at the units of both sides |
| `law {"when": "a.T"}` | `a.T is no condition` | compare it with something |
| `law {"let": {"y": "a.T+5 kg"}}` | `adds K to kg` | look at the units |
| `law {"let": {"y": "exp(a.T)"}}` | `exp of a quantity with unit K` | divide by a reference: `exp(a.T/(300 K))` |
| `law {"let": {"y": "a.m^a.lit"}}` | `has a variable exponent: divide by a reference first` | `(a.m/(1 kg))^a.lit` |
| `law {"let": {"y": "smooth(a.T)"}}` | `unknown function or formula smooth` | a function of section 2 or a formula with its full id |
| `law {"let": {"y": "heat.radiation_exchange(T1=a.T)"}}` | `heat.radiation_exchange needs` | give every input by name |
| `law {"event": false, "let": {"y": "floor(a.lit)"}}` | `floor() jumps; count with a state and an event row` | count in an event |
| `law {"do": [{"state": "a.lit", "by": "1 kg"}]}` | `1 kg has unit kg, needs 1` | the unit of the word; in a running row per second |
| `law {"when": "a.guide_odd>0"}` | `no word "guide_odd" in the book; add it to "words" with its unit and meaning` | add the word, or use one that is there |
| `law {"when": "speed>1"}` | `unknown name "speed"; it is no number and no let of this row` | a letter before it (`a.vx`), or put it under `num` or `let` |
| `law {"when": "b.T>1 K"}` | `b is not on the row` | add the letter to `on` |
| `law {"when": "l.view>0"}` | `l.view needs a link: a row with b in "on", or sum()` | add `b` to `on` |
| `law {"when": "w.moon>0"}` | `no constant or cycle "moon" in the book` | add it to `world` or `cycles` |
| `law {"when": "a.gets.light.warmth>0"}` | `"warmth" is not felt of light; it gives lux` | a felt name of the carrier |
| `law {"when": "draw()<0.5"}` | `draw() in a condition would be thrown at every instant` | leave it out; chance is not in this build |
| `law {"let": {"u": "v", "v": "u"}}` | `is worked out from itself` | break the circle |
| `law {"let": {"left": "1"}}` | `left has a meaning of its own; give the number or let another name` | another name |
| `law {"on": ["b"]}` | `on needs a, the thing it acts on` | add `a` |
| `law {"on": ["a", "s"]}` | `say where s is found, by a reference such as` | `{"a": "", "s": "a.owner"}` |
| `law {"on": ["a", "r"]}` | `no reaction names it under "by"` | name the law in the reaction |
| `law {"every": "1 s", "event": true}` | `say "event" or "every", not both` | one of them |
| `law {"at": "1 s"}` | `"at" needs "every"` | add `every`; there is no single date |
| `law {"every": "0.0001 s"}` | `"every" must be at least 0.001 s` | a running row |
| `law {"do": []}` | `does nothing; say what under "do"` | give it an action |
| `law {"status": "sure"}` | `status must be law, fit, model, estimate or decided` | one of these |
| `law {"instead_of": "guide.none"}` | `instead_of: no law "guide.none" in the book` | the id of a law |
| `law {"on": ["a", "b"], "path": "air", "do": [{"energy": "1 J", "from": "a", "to": "b"}]}` | `acts between two things but reads nothing of what joins them` | let the amount hang on a word of the link |
| `law {"on": ["a", "b"], "when": "l.touch>0", "do": [{"energy": "1 J", "from": "a", "to": "b"}]}` | `say with "path" which way it goes, one of` | add `path` |
| `law {"outside": "rain", "path": "air", "do": [{"move": "1 kg", "of": "gas", "from": "w", "to": "a"}]}` | `says only the tag gas of what comes from the outside; name the kind` | name one kind |
| `do {"heat": "1 J"}` | `unknown action [heat]` | one of `energy move turn state push send` |
| `do {"energy": "1 J", "to": "a"}` | `energy needs a giver and a taker` | say `from` and `to` |
| `do {"energy": "1 J", "from": "a", "to": "b.held"}` | `turns heat of a into b.held; say under "makes_work" by what` | `makes_work`, if something real does it |
| `do {"energy": "1 J", "from": "a", "to": "b.lit"}` | `b.lit is no store of energy; its unit is not J` | a word in J |
| `do {"energy": "1 J", "from": "w", "to": "a"}` | `energy from or to the outside needs a reason under "outside"` | `outside` with the reason, or better a real giver |
| `do {"energy": "1 J", "from": "a", "to": "radiant_heat"}` | `gives energy to radiant_heat, but no send of this law takes it along` | send it: `send`, `with`, `energy`, `from` |
| `do {"energy": "1 J", "from": "radiant_heat", "to": "a"}` | `takes energy from radiant_heat without reading how much of it arrived` | work the amount out from `a.gets.radiant_heat.flux` |
| `do {"move": "1 kg", "of": "water", "to": "b"}` | `a move needs "of" (which kind), a giver and a taker` | say all three |
| `do {"move": "1 kg", "of": "guide_gold", "from": "a", "to": "b"}` | `unknown kind guide_gold` | describe the kind first |
| `do {"move": "1 kg", "of": "water", "from": "a.held", "to": "b"}` | `a kind is moved from node to node; a.held holds only energy` | name the node |
| `do {"move": "1 kg", "of": "water", "from": "w", "to": "a"}` | `makes or ends water; say why under "outside"` | `outside` with the reason, or a giver |
| `do {"turn": "1 kg"}` | `turn needs r in "on"` | add `r`, and name the law in the reaction |
| `do {"state": "a.T", "by": "1 K"}` | `a.T is conserved or follows from what is conserved` | move `energy`; the temperature follows |
| `do {"state": "a.vx", "by": "1 m s^-1"}` | `a.vx is motion; only a push changes it` | `push` |
| `do {"state": "a.I", "by": "1 kg m^2"}` | `a.I is the inertia of a motion; say with "pays"` | say who pays |
| `do {"state": "a.lit", "by": "1", "pays": "a.held"}` | `a.lit is no inertia of a motion; nobody has to pay for its change` | leave `pays` out |
| `do {"state": "a.in", "by": "1"}` | `where a thing stands is changed by` | rooms are not in this build yet; `x`, `y`, `z` change by a push |
| `do {"state": "w.g", "by": "1 m s^-2"}` | `the world row cannot be changed by a law; put the quantity in a node of the place` | a word of an own node |
| `do {"state": "l.far", "by": "1 m"}` | `l.far is worked out by the kernel` | change the places |
| `do {"push": "1 N s"}` | `a push needs "by" (who pays for its work) or "to" (who takes the heat)` | a drive names `by`, a brake `to` |
| `do {"push": "1 N s", "along": "up", "by": "a.held"}` | `no motion "up" in the book` | `x`, `y`, `z`, `turned`, or a motion of your own |
| `do {"send": "guide_smoke"}` | `unknown carrier guide_smoke` | describe the carrier |
| `do {"send": "light", "with": {"P": "1 W"}}` | `light sends P, eta` | give every name under `sends` |
| `do {"send": "radiant_heat", "with": {"P": "1 W"}}` | `radiant_heat carries energy; say how much ("energy") and out of which store ("from")` | say both |
| `do {"send": "light", "with": {"P": "1 W", "eta": "1 lm W^-1"}, "energy": "1 J"}` | `light carries no energy` | leave `energy` out |
| `do {"send": "light", "with": {"P": "1 W", "eta": "1 lm W^-1"}, "from": "a"}` | `"from" says who gives the energy; say how much ("energy")` | leave `from` out, or say how much |
| `carrier {"sends": {}}` | `sends nothing, so nobody could hear it` | name a value with its unit |
| `carrier {"speed": "1 m"}` | `1 m has unit m, needs m s^-1` | a speed |
| `carrier {"speed": "w.c*(1+w.day)"}` | `reads w.day, which runs with time; send it as a value` | send it as a value |
| `carrier {"feel": {"P": "P/2"}}` | `"P" has two meanings` | another name for what is felt; only `"P": "P"` may keep the name |
| `carrier {"reads": {"wind": "m s^-1"}}` | `must be a word of a. (sender), b. (hearer) or m.` | a letter before the word |
| `carrier {"reads": {"m.T": "K"}}` | `"T" is worked out by the kernel and cannot be used here; give a word of your own for it` | a word of your own, such as `air_T`, that the node gives |
| `carrier {"least": {"loud": 1}}` | `least: loud is not felt` | a name under `feel` |
| `carrier {"within": {"P": [5, 1]}}` | `within: P must be [lo, hi], two numbers with lo below hi` | turn them about |
| `carrier {"step": 1}` | `step must lie between 0 and 1` | such as 0.1 |
| `carrier {"joins": "min"}` | `only "max" is known, else signals add up` | `max`, or leave it out |
| `carrier {"carries": "water"}` | `a carrier can only carry "energy"` | `energy`, or leave it out |
| `carrier {"adds": ["loud"]}` | `adds: loud is not sent` | a name under `sends` |
| `kind {"of": {"Fe": 0.9}}` | `its composition adds up to 0.900` | say what the rest is |
| `kind {"gas": true}` | `a gas needs "M", its kg per mol` | add `M` |
| `kind {"unit": "coin", "h": "1 J kg^-1"}` | `h and c_p are per kg, but it has no mass; say with "kg" what one unit weighs` | add `kg` |
| `kind {"h": "1e18 J kg^-1"}` | `more than its mass is worth` | look at the number |
| `kind {"of": {"C": 0.5, "H": 0.06, "O": 0.44}, "h": "-0.49e6 J kg^-1"}` | `its elements allow about` | `h` is the heat of formation, not the heat of burning |
| `reaction {"turn": {"water": 1}}` | `nothing is used up; give what is used up a negative amount` | amounts below 0 for what is used up |
| `reaction {"turn": {"iron": -1, "rock": 1}}` | `does not keep: Fe -1, rock +1` | balance it |
| `reaction {"turn": {"water": -1, "steam": 1}, "by": ["guide.nobody"]}` | `say with "by" which laws drive it (guide.nobody)` | the id of a law that is there |
| `file {"t": {"nodes": {}}}` | `has no node` | give it one |
| `file {"t": {"nodes": {"big pan": {}}}}` | `cannot be a name; leave out blanks and` | `big_pan` |
| `file {"t": {"nodes": {"p": {}}, "links": [{"a": "p"}]}}` | `a link needs two ends, a and b` | name both |
| `link {"b": "nobody"}` | `link to unknown node nobody` | a node of the thing, or `other_thing.node` |
| `link {"b": "p"}` | `has p at both ends` | two different nodes |
| `node {"colour": "red"}` | `the kernel does not know "colour"; it knows` | put your own words under `par` or `state` |
| `node {"stuff": {"guide_gold": "1 kg"}}` | `unknown kind guide_gold; describe it first` | describe the kind |
| `node {"stuff": {"water": "-1 kg"}}` | `less than nothing of water` | 0 or more |
| `node {"stuff": {"rock": "1e30 kg"}}` | `is more than the ledger can hold` | less than 2.4e27 kg, and 1.7e38 J |
| `node {"T": "400 K"}` | `has a T, but holds nothing that can have a temperature; give it stuff with c_p` | give it stuff |
| `node {"energy": {"lit": "1"}}` | `lit is 1 in the book; a store of energy is in J` | a word in J; else `par` or `state` |
| `node {"par": {"lit": "1"}, "state": {"lit": "1"}}` | `lit is given under par and under state; one of them must go` | `state` if a law changes it |
| `node {"state": {"height": "1 J"}}` | `height is a store, not a state` | put it under `energy` |
| `node {"state": {"lit": {"value": "2", "max": "1"}}}` | `is outside its own range` | look at `min` and `max` |
| `node {"state": {"lit": {"value": "1", "scale": 0}}}` | `the scale of lit must be above 0` | such as 0.001 |
| `node {"outside": true, "state": {"vx": "1 m s^-1"}}` | `is outside and has a speed vx other than 0; nothing can push what nothing changes` | do not let it move; a wind is a word of its own |
| `node {"ref": {"from": "other.node"}}` | `a reference must not be called from; signals use that word` | another name |
| `file {"carriers": {"guide_mute": {"sends": {"v": "1"}}}, "laws": [{"id": "guide.calls", "on": ["a"], "event": true, "do": [{"send": "guide_mute", "with": {"v": "1"}}]}]}` | `guide_mute has no speed, so it would never arrive` | give the carrier a `speed` |
| `file [{"id": "guide.half"}]` | `missing science; missing title` | add every key that it names (section 2) |

Names, numbers and forms that are wrong in other ways are told in the same manner; the text always says what was expected. Three more to know:

* `cannot be checked: ... is refused` only says that another row, which this one uses, has to be mended first.
* `... and ... both move heat between ... and ... by the path "..."; one of them must go, or, if both flows are real, one needs another path, a new name under "paths" (they are ... and ...)` is told only by `run` and `why`,
  when the thing is placed. The two keys name the laws, the nodes and the links. If it is one flow told twice, give one law `instead_of` if both act at the same link, else leave out the word that wakes one of them. If both
  flows are real, give one of them another path (5).
* `x and y take each other's place at thing.node` is told only by `run` and `why` too: each has the other under `instead_of`. Take one of the two out.

## 12. What this build does not do yet

Each of these is refused by name, with `... is not in this build yet`. Do not write around them with something that only looks alike.

<!-- not yet -->
| Input | What it is called | What it will be |
|---|---|---|
| `kind {"whole": true, "unit": "person"}` | `whole (counted kinds)` | people and animals counted one by one |
| `law {"near": "2 m"}` | `near` | laws between all who are close, without a link |
| `law {"rate": "1 s^-1"}` | `rate` | events by chance |
| `law {"ask": "a"}` | `ask` | questions to somebody who decides |
| `law {"choices": []}` | `choices` | the answers |
| `do {"state": "a.lit", "by": "draw()"}` | `draw()` | a number by chance |
| `do {"make": "heap"}` | `make` | a new thing during play |
| `do {"join": {"a": "a", "b": "b"}}` | `join` | a new link |
| `do {"cut": "l"}` | `cut` | the end of a link |
| `do {"end": "a", "into": "b"}` | `end` | the end of a thing |
| `do {"set": "a.owner", "to": "b"}` | `set` | another node under a reference |
| `do {"split": "a", "n": "2"}` | `split` | a part of a group for itself |
| `do {"put": "a", "in": "b"}` | `put` | into another room |
| `do {"send": "light", "with": {"P": "1 W"}, "to": "b"}` | `send to one receiver (to)` | a letter, a parcel |
| `do {"send": "light", "with": {"P": "1 W"}, "far": "9 m"}` | `send over a given way (far)` | a way of a given length |
| `do {"send": "light", "with": {"P": "1 W"}, "of": "water"}` | `send a load (of)` | stuff that is under way |
| `do {"send": "light", "with": {"P": "1 W"}, "amount": "1 kg"}` | `send a load (amount)` | the same |
| `do {"send": "light", "with": {"P": "1 W"}, "says": "a.owner"}` | `send a message (says)` | a message that names somebody |
| `law {"when": "same(a, a.gets.light.from)"}` | `the reference gets.light.from` | who sent what arrives |
| `law {"on": {"a": "", "s": "a.room"}}` | `room (rooms)` | the room in which something is |
| `law {"when": "a.in>1"}` | `in (rooms)` | the same |
| `law {"when": "a.aboard>1 kg"}` | `aboard (rooms)` | the mass of all that is in it |
| `node {"in": "hall"}` | `in (rooms)` | the same |
| `law {"when": "a.count>1"}` | `count (groups)` | many that are alike, as one node |
| `node {"count": 80}` | `count (groups)` | the same |
| `law {"when": "sum(b.m, b.room)>1 kg"}` | `sum with a second input` | a sum over all in one room |
| `do {"state": "a.time_rate", "by": "1"}` | `time_rate other than 1` | a place where time runs otherwise |
| `node {"par": {"time_rate": "2"}}` | `time_rate other than 1` | the same |
| `file {"shapes": {"heap": {}}}` | `shapes (things made during play)` | what `make` makes |

Until then everything stands in one open space: no walls hold back a signal, and `pass` of a carrier has no effect.

## 13. Known limits

* The shortest time is 1 ms. What comes and goes faster is not seen.
* A running row does not notice a pulse, and so does not pass one on. Let an event do that.
* Who moves is told anew what he hears of a lasting signal only at the ends of the steps in which he is worked out. No step takes him, or a sender who moves, further than 2.5 x `step` of the carrier, and at
  most a quarter, of the way between them (counted as 0.1 m at least). That is counted from where the two stand when his step begins. If the other one comes near meanwhile, so that the step is more than twice too long for the way that is left, it ends early and he is asked anew. So news can be late by one such step, but nobody passes a sender unheard. A pulse, and every new telling, finds him where he is at that instant.
* Two who are stepped apart and stay close together while both move fast make many short steps, up to the gap `budget`. A law that joins them lets them be stepped together.
* A narrow pulse over a store that itself changes evenly can be stepped over. Over a clock (`w.day`, `a.age`) it is not.
* A speed of a carrier that jumps on the way, or is 0 only in a very narrow stretch, is found only roughly.
* The same exchange written twice is found only if both laws name the same `path` and the same kind or tag.
* Constant friction without a condition that ends it at rest can push a little to and fro. Let friction hang on the speed, as dry friction does in section 7.
* What the laws of matter leave out stands in section 15.

## 14. The shipped laws and carriers

A law acts where all its words are there. `a.` and `b.` are the ends of a link as it names them, `c.` its third end, `l.` the link. `a.kg.water` means that the node must hold water. A law of a reaction
must find its fuel at `a`. "Event" acts once, all others run.

<!-- shipped laws -->
| Law | What it does | Words | Path |
|---|---|---|---|
| `burn` | a lit pile burns in the air of `b`, which must hold oxygen; gives heat, `radiant_heat` and `light`. `cg1` must be 1 J kg^-1 K^-1, `opening` above 0 | `a.cg1` `a.dense` `a.gap` `a.kg.dry_wood` `a.kg0` `a.lit` `a.lumens` `a.shines` `a.stick` `l.opening` | `rays` |
| `glow.spreads` | the glow grows, or shrinks if the pile is wet or cold | `a.kg.dry_wood` `a.kg0` `a.lit` `a.spread` | none |
| `glow.dies` | the glow ends when the fuel is used up | `a.kg.dry_wood` `a.kg0` `a.lit` `a.spread` | none |
| `boil` | water above its boiling point at the pressure `w.p_air` (373.15 K at 101325 Pa) boils into `b`; `opening` above 0. About 7 % too little boils, because it divides by `q` (4) | `a.face` `a.kg.water` `a.kg0` `l.opening` | none |
| `steam.fills` | water and steam in a closed vessel (`opening` 0) come into balance | `a.face` `a.kg.water` `a.kg0` `a.room` `l.opening` | none |
| `radiate` | heat rays between two nodes that see each other | `a.lid` `l.view` | `rays` |
| `carried.by.air` | heat by air or touch, W per degree | `l.draught` | `air` |
| `rays.warm` | takes up `radiant_heat` that arrives; needs `x`, `y`, `z`, as the sender does | `a.catch` | `rays` |
| `wall.gives` | Event: a closed vessel breaks when the pressure is too high; its gas goes to `b`, its work into `held` | `a.Di` `a.Do` `a.held` `a.kg.gas` `a.open` `a.room` `a.su` `l.opening` `l.wall` | `flow` |
| `heat.opens` | Event: sets `open` to 1 when it is hotter than `sets_off` | `a.held` `a.open` `a.sets_off` | none |
| `release` | Event: once `open` is 1, all of `held` is given off as `air_blast`, `flash` and heat, with `ground_wave` | `a.held` `a.open` `a.to_air` `a.to_ground` `a.to_light` `l.touch` | `push` |
| `breach.flow` | water of `a` runs over or through the wall `c` to `b` | `a.area` `a.kg.water` `c.sill` `c.top` `c.width` `l.crest` | `flow` |
| `breach.wear` | that water makes the gap in the wall wider and deeper | `a.area` `c.face_slope` `c.kg.soil` `c.sill` `c.tc` `c.thick` `c.top` `c.width` `l.crest` | `flow` |
| `river` | water runs down a bed from `a` to `b` | `a.area` `a.kg.water` `a.rough` `a.z` `b.area` `b.z` `l.length` `l.width` | `flow` |
| `fall` | weight, while `z` is above 0; `height` pays | `a.vz` `a.z` | none |
| `air.drag` | the air `b` brakes along `x` and `z`, while `z` is above 0 | `a.flat` `a.size` `a.v0` `a.vx` `a.vz` `a.z` `l.facing` | none |
| `flattens` | the pressure of the air ahead makes a fast body wider | `a.dense` `a.flat` `a.strong` `a.vx` `a.vz` `a.z` | none |
| `comes.apart` | Event: a body that has become too wide stops; its motion goes into `held` | `a.flat` `a.held` `a.open` `a.size` `a.v0` `a.vx` `a.vz` `a.whole` | none |
| `strikes.ground` | Event: a body that comes down to `z` = 0 stops; its motion goes into `held` | `a.held` `a.open` `a.v0` `a.vx` `a.vz` `a.z` | none |
| `weight.fails` | Event: a planet with more heat than its weight can hold flies apart; sends `ground_leaves` | `a.apart` `a.core` `a.core_r` `a.flying` `a.radius` `a.to_motion` | none |
| `piece.cools` | a piece takes the temperature of what lies around it, through its own inside, the film at its surface and heat rays | `a.cover` `a.inner_k` `a.size` `a.skin` `a.thick` `b.fluid_a` `b.fluid_k` `b.fluid_nu` `b.fluid_swell` `b.wind` `l.touch` `l.view` | `air` |
| `water.freezes` | water turns to `frozen_water` and back, at the point that belongs to how dry the rest is | `a.kg.water` `a.skin` | none |
| `water.dries` | water leaves as steam into `b`, or comes back as dew; above the boiling point at `press` it boils off | `a.bare` `a.cover` `a.inner_k` `a.kg.water` `a.size` `a.skin` `a.thick` `b.fluid_a` `b.fluid_k` `b.fluid_nu` `b.fluid_swell` `b.press` `b.steam_D` `b.wind` `l.touch` `l.view` | none |
| `water.seeps` | what lies around takes free water in through a bare surface, as earth does | `a.bare` `a.kg.water` `a.skin` `b.damp` `b.soaks` `l.touch` | `air` |
| `starch.swells` | starch hotter than about 65 C in open water takes it in between its grains, up to 2.5 kg for a kg of starch [unverified]; `wets` above 0, and `b` must hold water | `a.bare` `b.kg.water` `b.wets` `l.touch` | `pores` |
| `water.soaks.in` | open water goes into a piece that is drier than water, through a bare surface; `wets` above 0, and `b` must hold water | `a.bare` `a.skin` `a.thick` `b.kg.water` `b.wets` `l.touch` | `air` |
| `germs.die` | germs turn to `germ_remains`: slowly by age, and above 45 C by heat, at 60 C within minutes | `a.kg.germs` | none |
| `gut.opens` | germs of the gut come into the flesh, fastest at 37 C, not at all below -10 C or above 45 C | `a.kg.gut_germs` | none |
| `gut.germs.die` | germs of the gut die of heat above 45 C and leave `gut_remains` | `a.kg.gut_germs` | none |
| `fat.turns.in.air` | fat goes rancid with the oxygen that gets in from `b` | `a.kg.fat` `a.skin` `b.press` `l.touch` | none |
| `collagen.loosens` | the fibre of bone and hide turns to protein that germs can eat, very slowly in the cold, fast in boiling water | `a.kg.collagen` | none |
| `muscle.stiffens` | the fuel of dead muscle turns to `lactic_acid` | `a.kg.muscle_fuel` | none |
| `eaten.in.air` | germs eat protein with the oxygen that gets in from `b`, and grow | `a.kg.protein` `a.skin` `b.press` `l.touch` | none |
| `eaten.without.air` | germs eat the rest of the protein without oxygen, half as fast; `methane` and `ammonia` go to `b` | `a.kg.protein` `a.kg.water` `a.skin` `b.press` `l.touch` | none |
| `starch.eaten.in.air` | the same as `eaten.in.air` for starch, but no germs grow of it | `a.kg.starch` `a.skin` `b.press` `l.touch` | none |
| `starch.eaten.without.air` | the same for starch without oxygen | `a.kg.starch` `a.kg.water` `a.skin` `b.press` `l.touch` | none |
| `fat.eaten.in.air` | the same for fat; without oxygen fat is not eaten | `a.kg.fat` `a.skin` `b.press` `l.touch` | none |
| `germs.settle` | germs fall out of the air `b` on the piece, as many as that air holds | `a.skin` `b.falls_in` `b.kg.germs` `b.press` `l.touch` | `air` |
| `flames.spread` | the share `alight` of the skin that burns grows while the flame and the space give it more heat than it needs, and shrinks while they give less | `a.alight` `a.inner_k` `a.kg0` `a.kindles` `a.size` `a.skin` `a.thick` `b.fluid_a` `b.fluid_k` `b.fluid_nu` `b.fluid_swell` `b.wind` `l.touch` `l.view` | none |
| `heat.chars` | what is `burnable` in the skin that burns turns to `char` and burnable gases, which go to `b`; `b` pays the heat | `a.alight` `a.inner_k` `a.kg.dry_wood` or another kind that burns, `a.kg0` `a.size` `a.skin` `a.thick` `b.fluid_a` `b.fluid_k` `b.fluid_nu` `b.fluid_swell` `b.wind` `l.touch` `l.view` | `flame` |
| `layer.dries` | the water of the layer that burns goes to `b` as steam | `a.alight` `a.inner_k` `a.kg.water` `a.kg0` `a.size` `a.skin` `a.thick` `b.fluid_a` `b.fluid_k` `b.fluid_nu` `b.fluid_swell` `b.wind` `l.touch` `l.view` | `layer` |
| `char.glows` | above 700 K char burns with the oxygen that reaches the skin; its heat is set free at the skin and goes in or out as the ways let it, so a thick piece keeps little of it | `a.cover` `a.inner_k` `a.kg.char` `a.kg0` `a.size` `a.skin` `a.thick` `b.fluid_a` `b.fluid_k` `b.fluid_nu` `b.fluid_swell` `b.wind` `l.touch` `l.view` | `glow` |
| `methane.flames` | `methane` burns in the space, as fast as gas and air mix and as there is oxygen | `a.mixes` | none |
| `carbon_monoxide.flames` | `carbon_monoxide` burns in the space, as fast as gas and air mix and as there is oxygen | `a.mixes` | none |
| `ethylene.flames` | `ethylene` burns in the space, as fast as gas and air mix and as there is oxygen | `a.mixes` | none |
| `fire.draws.oxygen` | `oxygen` goes into a fire space and out of it, by the draught of what is hot. Each gas has a law of its own, for a law is done as a whole and a gas that runs short would hold the others back | `a.hollow` `a.kg.oxygen` `a.rise` `a.room_kg` `b.press` `l.touch` | `flow` |
| `fire.draws.nitrogen` | the same for `nitrogen` | `a.hollow` `a.kg.nitrogen` `a.rise` `a.room_kg` `b.press` `l.touch` | `flow` |
| `fire.draws.carbon_dioxide` | the same for `carbon_dioxide` | `a.hollow` `a.kg.carbon_dioxide` `a.rise` `a.room_kg` `b.press` `l.touch` | `flow` |
| `fire.draws.steam` | the same for `steam` | `a.hollow` `a.kg.steam` `a.rise` `a.room_kg` `b.press` `l.touch` | `flow` |
| `fire.draws.methane` | the same for `methane` | `a.hollow` `a.kg.methane` `a.rise` `a.room_kg` `b.press` `l.touch` | `flow` |
| `fire.draws.carbon_monoxide` | the same for `carbon_monoxide` | `a.hollow` `a.kg.carbon_monoxide` `a.rise` `a.room_kg` `b.press` `l.touch` | `flow` |
| `fire.draws.ethylene` | the same for `ethylene` | `a.hollow` `a.kg.ethylene` `a.rise` `a.room_kg` `b.press` `l.touch` | `flow` |
| `fire.shines` | rays of a flame to what lies around it | `a.shines_m2` `l.view` | `rays` |

What the shipped carriers send and what is felt of them. `within` is in the unit of what is sent, `least` in that of what is felt; "none" means no limit. All of them are told anew after a change by `step`.

<!-- shipped carriers -->
| Carrier | Sends | Felt | Least | Within | Step | Carries energy |
|---|---|---|---|---|---|---|
| `radiant_heat` | `P` W | `flux` W m^-2, `all` W | `flux` 0.5 | none | 0.1 | yes |
| `light` | `P` W, `eta` lm W^-1 | `lux` lx | none | none | 0.1 | no |
| `flash` | `E` J, `eta` 1 | `exposure` J m^-2 | none | `E` 1 to 1e25 | 0.1 | yes |
| `air_blast` | `E` J | `over` Pa, `lasts` s, `wind` m s^-1 | none | `E` 1 to 4.2e19 | 0.1 | yes |
| `ground_wave` | `E` J | `shake` m s^-1, `strength` 1 | none | `E` 1 to 1.6e18 | 0.1 | no |
| `ground_leaves` | `v` m s^-1 | `speed` m s^-1 | none | none | 0.1 | no |

So `radiant_heat` of `P` watts is felt only up to the distance at which `P/(4*pi*r^2)` is 0.5 W m^-2: 13 W reach 1.4 m, 1000 W reach 12.6 m. Farther away it warms nothing, and what was sent stays under way.

## 15. Matter: one notion for all that was alive, and for the rest

**A piece of matter is a list of kinds in kg, its heat, a few numbers of its shape, and its age.** A dead body, a joint of meat, a loaf, a log and a stone are the same sort of node and stand under the
same laws. What it was in life is read by no law, and neither is its age. Fresh, rotten, frozen and dry are read off the kinds when somebody asks; nobody stores them.

One inner node is the piece, one outside node is what lies around it, one link joins them. `matter.json` holds six samples (`body`, `joint`, `strip`, `loaf`, `log`, `warm_stone`) and `lump`, the pattern by which the
engine runs every piece: there the host tells what lies around (16). The air of the samples is that of Earth, an example and no rule.

| Word | Where | What it holds |
|---|---|---|
| `skin`, `size`, `thick` | piece | surface, breadth, and thickness through which heat and water must go |
| `inner_k` | piece | how well its inside leads heat: flesh 0.5, wood 0.15, stone 2.5 W/(m K) [unverified] |
| `cover` | piece | heat resistance of what covers it, such as clothes, in m^2 K/W; 0 for none |
| `bare` | piece | 1 for cut meat, about 0.1 for whole hide [unverified] |
| `wind`, `fluid_k`, `fluid_nu`, `fluid_a`, `fluid_swell`, `press` | around | speed, heat conductivity, viscosity, heat diffusivity, swelling (1/T for a gas) and pressure of air, water or ground alike |
| `steam_D`, `falls_in` | around, only a gas | how fast water vapour spreads in it, and how fast dust settles out of it |
| `soaks`, `damp` | around, only ground | how fast it takes free water in, and the water activity at which it takes no more |
| `wets` | around, only water | share of the skin that open water lies against; `water.soaks.in` and `starch.swells` also need `water` among the kinds of the outside node. **Leave the word out where there is no open water, do not write 0**: earth with `soaks` and `wets` is refused, for both laws move water by the path `air` |
| `alight` | piece, a state | share of the skin that burns; 0 for what does not burn |
| `touch`, `view` | link | 1 if the whole skin touches, and sees, what lies around |

* The laws hold no number of the air of Earth: work these words out of the gases, the pressure and the temperature of the place. The rates of the germs are those of germs of the Earth.
* **What is missing stops only its own law.** Water and ground give no `steam_D` and no `falls_in`: nothing dries there and no germs settle, but the piece cools, freezes and rots. Without air give `fluid_k` 1e-9 W/(m K) and no `press`:
  then little more than heat rays acts, and nothing rots.
* A kind that a law uses up must stand under `stuff` or come later by another law or by a hand; without `germs` in the piece and in the air nothing rots.
* Do not give a piece a `lid` or its link a `draught`: `radiate` and `carried.by.air` would tell the heat of `piece.cools` twice. The hearths still use those two, so for now there are two ways to tell heat that goes to the air.
* `germ_remains` is what germs leave that died in the flesh, `gut_remains` what is left of those that died in the gut and never touched it. Only `germs` and `germ_remains` count as rot, so a beast cooked whole is not rotten.
* `salt` is there so that the mass of salted food closes. No law reads it yet.

By hand for `warm_stone`: 10 kg of rock at 37 C in air of 15 C. Film 5.4 and rays 5.8 W/(m^2 K) at the surface and 0.2/(6 x 2.5) m^2 K/W inside make 1.46 W/K over 0.15 m^2, so it has about 28.0 C after 1 h and 19.7 C after 3 h.

### Fire

**A fire is one space of gas, and in it any number of pieces.** Fuel, a body, a loaf and a hide are the same sort of piece; no law asks which of them is the fuel. The thing `fire` of `matter.json` is the pattern: 4 kg of sticks, lit.

| Node | What it is | Its own words |
|---|---|---|
| `space` | the hot gas over and between the pieces, an inner node with seven gases | `hollow` opening of the draught, `rise` height of the hot gas, `shines_m2` surface of the flame, `room_kg` gas that the space holds, `mixes` time in which gas and air mix; `press`, `wind` and the words of the fluid are those of hot air |
| `laid` | one piece; a host copies it for every further one, each with its own link to `space` | the words of a piece, `kg0` its mass when it was laid, `kindles` time in which a flame grows e-fold, and the state `alight` |
| `here` | the air outside | must hold all seven gases, 0 kg of those it has not: `nitrogen`, `oxygen`, `steam`, `carbon_dioxide`, `methane`, `carbon_monoxide`, `ethylene` |

* What happens: the skin that is `alight` turns to `char` and burnable gases (`heat.chars`), the gases burn in the space if there is oxygen, `char` glows, and the draught brings air and takes smoke away. What cannot burn (`bone_mineral`, `salt`, metal, stone) is left as it is.
* **The moisture of a fuel is the water of the piece and nothing else.** So wet wood burns slowly or goes out by the same laws by which dry wood burns.
* Out of the laws, written nowhere: a single log goes out and a stack burns on; much water smothers a stack; a body on little wood is only warmed, on enough wood its fat burns too and bone and ash are left.
* **A gas that is missing in `here` or in `space` puts its `fire.draws` to sleep: without oxygen the fire smothers, and any other gas piles up in the space.** This is the first thing to look at when nothing burns.
* The link of a piece in a stack has a `view` below 1 (0.35 [unverified]), for its pieces see each other; a single piece has 1. A body on a pyre has 1 too.
* A piece may also lie in burning air without a space of its own: give the outside node a temperature above 600 K, and the piece `kg0`, `kindles` and `alight` 0. It takes fire by itself.
* The hearths (`burn`, `glow.spreads`, `glow.dies`) keep their own way for now. Do not give a pile `lit` and `alight` at once: its wood would burn twice.

What the shipped book gives, with wood at 20 % water in air of 15 C, a body of 70 kg:

| What | Result |
|---|---|
| 4 kg of sticks 3 cm thick | after 2 h 0.028 kg of ash and 0.013 kg of char |
| one log of 10 kg | goes out; 8.4 of 8.4 kg of dry wood left |
| body on 30 kg at 45 % water | only warmed: after 4 h 12.6 of 12.6 kg of fat left, 103 C |
| body on 30 kg | after 1 h 5.1 kg of fat left, after 4 h bones, 1.7 kg of char and 2.4 kg of fat |
| body on 60 kg | flesh and fat gone within 1 h, after 3 h bones with 1.4 kg of char, after 5 h with 0.7 kg |
| body on 100 kg | flesh and fat gone within 1 h, bones and ash after 6 h |
| body, 1 h in a room of 1150 K with 8 % oxygen | flesh and fat gone, 2.1 kg of char, 877 C |

Known limits of fire:

* **Little wood does too much to a body.** 14 kg of wood burn one of 60 kg to bones and char within 3 h, for its fat burns with all the skin that is alight and one node knows no wet core. In nature a pyre needs far more [unverified]. This is a fault and not solved.
* Near the edge between burning on and going out the result hangs on `view`, `mixes`, the thickness of the sticks and the numbers of `flames.spread`. They were fitted to what is plausible, not measured [unverified].
* `alight` stays as it was on char in a space that is still hot, and falls when the space cools. Whether something burns is `alight` and fuel together.
* There is no tar, no soot and no sulphur, ash does not melt and bone loses no carbon dioxide.

### Known limits of matter

* One node has one temperature, the mean. The resistance of the inside is in the law, the core is not: it stays warmer than the mean for hours, in a carcass of tons for days, so its rot in the first days comes out too slow.
* `skin`, `size` and `thick` do not shrink while the piece rots. What is left at the end dries and cools a little too fast.
* No germ lives above 45 C and there are no spores, so in air hotter than that a body dries without rot. In nature some rot goes on there [unverified].
* After the germs are gone fat is only turned by the oxygen of the air, and slowly. Without air it stays for ever.
* Rot without air ends at methane and carbon dioxide at once. In nature acids and alcohol come first. Mass and elements close, the products are too simple. The way of protein takes up about 1.0 MJ per kg, a small difference of large numbers of which even the
  sign is not certain [unverified].
* There is one group of germs and no moulds, which go on in drier food, so half-dry food keeps too well here. Germs eat no `dry_wood`.
* There are no insects, so carrion in the warm open is lost too slowly.
* In a place without any air ice does not turn to vapour, for `water.dries` sleeps without `press`; `why` says so.
* The boiling part of `water.dries` counts a water activity below 0.05 as 0.05, so the last grams of bound water leave a little too early.
* Salt does not hold germs back, and smoke does nothing. Sulphur is left out, so `ammonia` is the only gas that smells.

## 16. For a program that drives a world

A program can hold a world of its own and tell it what lies around. That is not reached by files or by `we laws`; the calls are those of `we_laws::World`. In such a hosted world each outside node stands in a room, which is only a name.

| Call | What it does |
|---|---|
| `tell(room, kelvin)` | tells the temperature of a room, and nothing else |
| `tell_around(room, around)` | tells temperature, kinds and words of a room at once. Of the kinds only the ratios matter. The kinds that the text gives to the outside node then do not count, so tell all seven gases to a `fire`; a word that is not told keeps the value of the text |
| `place_in(id, thing, rooms)` | places a thing whose outside nodes stand in these rooms |
| `take(node, share)` | takes a share of every kind, and other shares for named kinds, with their heat, out of a node: a `Lot`. A kind that is not named goes along with the common share |
| `pour(node, lot)` | puts a lot into a node that is there; the heats mix |
| `place_lot(id, thing, rooms, lots)` | places a thing and fills its nodes from lots, with their heat, states and age |
| `outside_gain(node)` | what an outside node has gained since it was placed, by kind; below 0 is what it gave |

* What is told is no flow: nothing is booked. What a piece gave to the room or took from it stands in the account of the outside node. Read it before the world is dropped, else that mass is lost.
* **The shape does not go along with a lot**, for `par` cannot change in a running world. Whoever divides a piece takes all of it (share 1) and places each part, the rest too, with a shape of its own.
* What is taken and what is left add up to the smallest amount of the ledger. So an old carcass gives old meat: the germs, the lost protein and the temperature go along.

| Call | What is refused, with the world as it was | What to do |
|---|---|---|
| `tell_around` | a world that is not hosted | make it with `World::hosted` |
| `tell_around` | an unknown kind or word; a word in another unit | describe it in the book first; the unit of the book |
| `tell_around` | a number that is not finite, less than nothing of a kind, a temperature that is not above 0 K | mend the number |
| `tell_around` | other names than at the first telling of this room | tell the same kinds and words each time, 0 for a kind that is gone; or take another room |
| `place_in`, `place_lot` | an outside node without a room, or a room that was not told yet | name the room and tell it first |
| `take` | a share below 0 or above 1 | a share from 0 to 1 |
| `take`, `pour` | an outside node | only what is inside can be taken or filled |
| `take`, `pour` | a node that moves, or one whose stores of energy or `height` are not 0 | bring it to rest and empty the stores first |
| `pour` | a lot whose states differ from those of the node | pour only what is in the same state |
| `place_lot` | what `place_in` or `pour` refuses | as there |
| `Lot::at` | an unknown kind, less than nothing of one, a temperature that is not finite or not above 0 K | mend the number |
