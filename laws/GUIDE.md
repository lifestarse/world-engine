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
| `world` | `{"g": "9.80665 m s^-2"}` | constants, read as `w.g`. `T_air` is the temperature of every node that gives none. A constant takes the place of a constant with the same name and unit inside formulas |
| `cycles` | `{"day": "86400 s"}` | lengths of things that come round; `w.day` is a plain number that goes from 0 to 1 in each round and starts at 0 with the world |
| `words` | `{"lid": ["m^2", "surface that sends heat rays"]}` | every word that a node or link has, with unit and meaning |
| `fields` | `["height"]` | names of energies that hang on a place, such as height; in J |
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
reference first: `exp(-a.z/w.H_air)`. An exponent of something with a unit must be a constant. `floor` is refused in a running row, because it jumps.
A comparison is told as a condition; for 1 or 0 write `if(a.T>300 K, 1, 0)`. Limits: 20 000 characters in one text, 100 brackets inside each other, 1000 operations (20 000 with those of the formulas it calls).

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
| `tags` | names for a group of kinds, such as `["loose"]`; a law can move all of a tag. `gas` is the tag of all gases |
| `src`, `source` | where the numbers come from |
| `whole` | not in this build yet |

A kind needs a name without a dot and without a slash that is no word of the book.

`checks` of a book are tests on kinds. The shipped one compares `h` of what holds C, H, O, N, S with the heat its elements can give.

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
| running | none | per second: W, kg s^-1, N | as long as `when` holds |
| event | `"event": true` | whole: J, kg, N s | at the ms at which `when` becomes true, once. It can happen again after `when` was false |
| dated | `"every": "3600 s"` | whole | at the dates at which `when` holds |

An event whose condition holds from the start happens at once. `every` is at least 0.001 s, and it and `at` may read nothing that changes.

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
| `a.height` | `J` | a field; 0 if it has none |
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
| `q` | `J kg^-1` | heat that the reaction sets free for each unit used up; below 0 if it takes heat |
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
| `by` | by how much, not to what: `"-a.lit"` in an event makes it 0 |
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

A law on `a` and `b` that moves something must read a word of the link: what joins them decides how much goes. Two laws that move the same thing the same way between the same two
nodes are refused when the thing is placed, because it would count twice; `instead_of` says which one holds.

## 6. Signals: what is sent and arrives later

A carrier says how something travels and what is felt of it: rays, a sound, a smell.

<!-- keys: carrier -->
| Key of a carrier | What it holds |
|---|---|
| `sends` | what is sent: names with units, `{"P": "W"}`. At least one |
| `speed` | how fast, in m s^-1. Without it nobody can send it |
| `feel` | what is felt: names with expressions. They may use each other. Left out: what is sent is felt. A felt name must differ from every sent one, unless it hands that value on as it is: `{"P": "P"}` |
| `num` | numbers of its own |
| `reads` | words that `speed` and `feel` use, with units: `a.` is the sender, `b.` the hearer, `m.` the first outside node linked to the hearer, else to the sender (the air around, with its wind) |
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

| Who sends | What it is | Who feels it |
|---|---|---|
| a running row | a lasting signal. It begins when the sender is placed or the condition becomes true, and ends when the condition ends. It is told anew when a value or the distance has changed by `step` (10 %) | running rows and events |
| an event or a dated row | a pulse, felt for one instant | only events. A running row does not notice it |

Values that are all 0 are silence: a pulse of them is not sent.

**Energy.** What is sent with `energy` leaves the giver at once and waits under `outside` as `~out.E.under way/<carrier>`. A hearer takes his part with
`{"energy": "a.catch*a.gets.radiant_heat.flux", "from": "radiant_heat", "to": "a"}`. What nobody takes stays there. A law that takes must read how much arrived. More taken than sent is the
gap `overdrawn`.

Several signals can be watched without a hearer: `--seen-from 10m` tells what of each would be felt there and when. A carrier that reads a direction or a word of the hearer
answers `hangs on ...; put a node there that hears it`.

## 7. Motion and height

The shipped book has the motions `x`, `y`, `z` with the speeds `vx`, `vy`, `vz`, and `turned` with `spin`. A node moves if it has the speed under `state`. Then its place changes by itself; only a `push` changes the speed.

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

Write drive and brake as two rows, as here. In one push only their difference would be paid; the check tells that as a note.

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
| `par` | words that never change |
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

`run` gives `wakes` (which laws act on each thing, and which events happen at once), `states`, `events`, `gaps`, `outside`, `books` and, if asked, `seen`. `books` must say `"close": true`. If a law is missing under
`wakes`, ask `why`: it lists for each place where the letters fit every word that is lacking, with unit and meaning, or another reason under `because`. If the letters fit nowhere,
`hint` says what the law needs, such as a link.

Units are told in base units: `kg m^2 s^-2` is J, `kg s^-3` is W m^-2, `m^-2 cd` is lx.

An event with `"done": false` was due and could not happen; a gap says why.

A gap has a place (`at`), a `sort` and a `text`. It is told once, with the first instant (`at_ms`). The law does nothing there while it lasts, but for `unpaid`, `budget`, `unbounded` and
`overdrawn`, where it goes on. A running row that is stopped, or of which a sent value has no number, sends nothing either: who hears it hears it end.

| Sort | What it means | What to do |
|---|---|---|
| `range ...` | a formula or a carrier was asked outside the range in which it is true. Of a carrier it names the sender, or the sender and the hearer | another formula, or a condition that keeps the law inside |
| `math` | a division by zero, a root of something below 0 | guard it: `max(x, ...)`, or a condition |
| `uphill` | heat would run from cold to hot without enough work | turn giver and taker about, or let a store pay |
| `backwards` | the reaction would run back | `"reverse": true`, or a condition |
| `motion` | a push that only heat pays would drive | name a store under `by` |
| `lift` | mass goes up and nobody pays | `by` in the move |
| `inertia` | an inertia would not stay above 0, or something without mass is pushed | a condition |
| `not done` | an event wanted more than there is, or read what has no value | ask in `when` whether there is enough |
| `stuck` | even the shortest step gives no result | look for a rate that is far too large |
| `budget` | too many steps in one day; what follows is rougher | look for a law that switches on and off, or a rate far too large |
| `unbounded` | a rate by the clock cannot be bounded (`tan`, `gamma`) | write it otherwise |
| `no place <node>`, `no word <node> <word>` | sender or hearer lacks `x`, `y`, `z` or a word of `reads`. Each that is lacking is told by itself. `no word <from> <to> <word>`: neither has a link to something outside | give the node the word, or link it |
| `distance <from> <to>` | the distance is no finite number | look at the places |
| `overdrawn` | more energy was taken from a carrier than was sent | the hearers together take more than there is; check their surfaces |
| `unpaid` | a running row says more than it sends: it acts only in part, because it stands near a strict threshold (`<`, `>`), near the end of a store or near 0 K, and what it says is more than a tenth too high | let what is sent and its energy both hang on what is left, over a wide range, such as `10 W*min(1, a.held/20 J)`; a strict condition is no cure, the row can hover at it |
| `endless` | one signal sets off more than 1000 events | look for events that set each other off |

If more than 100000 signals are on their way, the run ends with an error. Look for three or more nodes that answer each other's pulses: the pulses double at every hop. Let an answer need something that
is used up, or count the answers in a state.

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

Names, numbers and forms that are wrong in other ways are told in the same manner; the text always says what was expected. Two more to know:

* `cannot be checked: ... is refused` only says that another row, which this one uses, has to be mended first.
* `... and ... both move heat between ... and ... by the path "..."; one of them must go` is told only by `run` and `why`, when the thing is placed. Give one of the two laws `instead_of`,
  or leave out the word that wakes it.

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
* Constant friction without a condition that ends it at rest can push a little to and fro. Let friction hang on the speed.
