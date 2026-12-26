# Front-end specification

What `aes-dsl` must do to turn a program into the IR. This file defines the language;
`docs/language-spec.md` says where every other rule lives. Where this file and the code
disagree, the code is wrong until the disagreement is argued out.

## 0. Who builds what

| Stage | Where |
|---|---|
| `lex`, `parse`: source to `syntax::Module` | `syntax.rs` tokens (logos) and `parser.lalrpop`, written by the user for all of Python 3.14; `lex.rs` adds indentation and line structure, and each construct outside §1 has its own grammar rule that names it in a `DSL007` |
| `check`: imports, names, types, narrowing | `check.rs`, with the types in `ty.rs` |
| `lower`: runs the program, returns the JSON of `scene` | `eval.rs` (the interpreter and its budgets), `lower.rs` (§8) |
| The builtins both of those know | `builtins.rs`: one enum each, so neither stage can have one the other lacks |
| What was there before | `aes-ir` (IR types, `Scene::from_value`, `validate`, canonical JSON), `native` (`aesthetic._ir`), `prelude`, the goldens, `examples/invalid/type_errors.py` |

```
source ─lex→ tokens ─parse→ Module ─check→ Checked ─lower→ serde_json::Value ─from_value→ Scene ─validate
                                      ↑ prelude modules (lexed, parsed, checked the same way)
```

`aes_dsl::compile` already chains these. Each stage reports **every** finding it can, as
`aes_ir::Diagnostic` with a 1-based `line`, and the next stage runs only if the previous one found
nothing. The LLM repairs from these, so a finding says what is wrong (`message`), what was
expected and what was found (`expected`, `actual`), and the code's hint says how to fix it.

What must not change: `compile`'s result, the codes, and the tests in §10.

## 1. The language in one page

A program is a Python module of the typed subset below. It imports `aesthetic`, builds immutable
values, and binds the final one to the module-level name `scene`. It cannot read files, the clock,
the network, the environment or a random source; the language has none of them. The same source
always gives the same IR.

```python
import aesthetic as ae
from aesthetic.units import cm, deg, s

look = ae.presets.clean().replace(environment=ae.light.flat("#1a1c20"))
stage = ae.geo.stage("stage", material=ae.mat.plastic("#2b2d33", roughness=0.8))
puck = ae.place_on(ae.geo.cylinder("puck", radius=cm(14), height=cm(3)), stage)
scene = ae.scene("main", nodes=[stage, puck], camera=ae.cam.shot("cam", target=puck), look=look)
```

What constructs the subset needs was measured on the prelude and the examples, so it is exactly
what they use. **P** = the prelude uses it, **E** = an example does.

| Construct | | Construct | |
|---|---|---|---|
| `import m`, `import m as n` | P E | `from m import a as b, c` (also parenthesized, multi-line) | P E |
| `x = e`, `a, b, c = e`, `x: T = e` | P E | `def` with defaults, `*args`, keyword-only (after `*`) | P |
| annotations on parameters and results | P | `def f[N: Bound](...)` (PEP 695 type parameters) | P |
| `class C(Base):` with a docstring body only | P | `return`, `if`/`elif`/`else`, `for x in e:` | P |
| `raise ValueError(msg)` | P | docstrings (a string statement) | P E |
| calls with keywords and `*e` | P E | attributes `a.b` | P E |
| tuple, list, dict displays, `*e` inside them | P E | list, generator, dict comprehensions with `if` | P |
| `+ - * / **`, unary `-`, `not`, `and`, `or` | P E | `< <= > >= == != in`, chained (`a <= b <= c`) | P |
| `a if c else b` | P | subscripts `a[i]`, slices `a[i:j]`, `a[i:]` | P |
| `|` in annotations only (`X \| None`) | P | | |

Not in the subset, so each is `DSL007` with a message that names it: `while`, `try`, `with`,
`lambda`, `global`, `nonlocal`, `del`, `assert`, `yield`, `async`, decorators, f-strings and string
prefixes, `**kwargs` parameters, augmented assignment (`+=`), assignment to an attribute or an
item, walrus, star-imports, relative imports, `match`, set displays, `@`, `//`, `%`, bitwise
operators outside annotations, complex numbers, nested `def`, a `class` body with anything but a
docstring.

There is no mutation anywhere: no operation changes a value, so lists and dicts behave as
immutable ones.

There is no reflection either: `geo.solidify` rebuilds the node field by field, and
`tests/stages.rs` checks that it names every field of `Node`.

## 2. Lexical structure

- Source is UTF-8. Identifiers are ASCII (`[A-Za-z_][A-Za-z0-9_]*`); strings may hold any text,
  Korean included. Lines end at `\n`; a `\r` before it is ignored.
- **Indentation** is spaces only; a tab in indentation is `DSL007`. A block's lines share one
  indentation; each deeper block is an `Indent`, each return a `Dedent`; an indentation that
  matches no open level is `DSL007`. Blank lines and comment-only lines are ignored entirely and
  produce no `Newline`.
- A logical line continues across physical lines inside `()`, `[]`, `{}` (no `Newline`, no
  indentation tokens there). A backslash continuation is not in the subset.
- `#` starts a comment to the end of the line.
- **Numbers:** `123`, `1_000`, `1.5`, `.5`, `1.`, `1e-3`, `2.5E+2`. No hex, octal, binary, no
  suffixes. An integer literal beyond `i64` is `DSL007`.
- **Strings:** `'...'`, `"..."`, `'''...'''`, `"""..."""`. Escapes: `\n \t \r \\ \' \" \0`, `\xHH`,
  `\uHHHH`, `\UHHHHHHHH`, backslash-newline (continues the string). Any other escape is `DSL007`.
  No prefixes. Adjacent literals are not concatenated.
- **Keywords:** `and as class def elif else for from if import in is not or raise return None
  True False`. The rest of Python's keywords are reserved too, so a program cannot name a variable
  `while` or `lambda`; using one is the `DSL007` above.
- **Symbols:** `( ) [ ] { } , : . ... = -> + - * / ** < <= > >= == != |`. `*` is both the
  operator and star-args/star-expression, `->` only in `def`, `...` only inside `tuple[...]`.
- Each keyword and symbol is its own `TokenKind` variant; the grammar's `extern` block names them
  by their text, so its rules read `"def"`, `"**"`.

## 3. Grammar

EBNF; `NL` is `Newline`, `INDENT`/`DEDENT` as lexed. Precedence is Python's.

```
module      = { stmt } EOF
stmt        = simple NL | compound
simple      = import | from_import | assign | ann_assign | return | raise | expr_stmt
import      = "import" dotted ["as" NAME] { "," dotted ["as" NAME] }
from_import = "from" dotted "import" ( alias {"," alias} | "(" alias {"," alias} [","] ")" )
alias       = NAME ["as" NAME]
assign      = target { "=" target } "=" exprs          -- a, b = c ; x = y = 1
target      = NAME | target_tuple                       -- only names and tuples of them
ann_assign  = NAME ":" expr [ "=" expr ]
return      = "return" [ exprs ]
raise       = "raise" expr
compound    = def | class | if | for
def         = "def" NAME [ "[" tparam {"," tparam} [","] "]" ] "(" [params] ")" ["->" expr] ":" block
tparam      = NAME [ ":" expr ]
params      = param {"," param} [","]        -- `*` or `*name` switches to keyword-only
param       = NAME [":" expr] ["=" expr] | "*" [NAME [":" expr]]
class       = "class" NAME ["(" [expr {"," expr}] ")"] ":" block
if          = "if" expr ":" block { "elif" expr ":" block } [ "else" ":" block ]
for         = "for" target "in" exprs ":" block
block       = NL INDENT stmt {stmt} DEDENT | simple NL      -- one-line `if x: return 1` is allowed
exprs       = expr {"," expr} [","]                         -- a bare tuple when there is a comma
expr        = ifexp
ifexp       = or ["if" or "else" expr]
or          = and {"or" and}
and         = not {"and" not}
not         = "not" not | compare
compare     = bitor { ("<"|"<="|">"|">="|"=="|"!="|"in"|"not" "in"|"is"|"is" "not") bitor }
bitor       = sum {"|" sum}                                 -- types only (§5.1)
sum         = term {("+"|"-") term}
term        = factor {("*"|"/") factor}
factor      = ("-"|"+") factor | power
power       = postfix ["**" factor]
postfix     = atom { "." NAME | "(" [args] ")" | "[" subscript "]" }
atom        = NAME | NUMBER | STRING | "None" | "True" | "False"
            | "(" [ star {"," star} [","] ] ")"             -- () is the empty tuple; (e) is just e
            | "(" expr comp ")"                             -- generator
            | "[" [ star {"," star} [","] ] "]" | "[" expr comp "]"
            | "{" [ expr ":" expr {"," expr ":" expr} [","] ] "}" | "{" expr ":" expr comp "}"
star        = ["*"] expr
comp        = "for" target "in" or { "if" or } { "for" target "in" or { "if" or } }
args        = arg {"," arg} [","]
arg         = ["*"] expr | NAME "=" expr | "**" expr
subscript   = expr | [expr] ":" [expr]
```

`def` and `class` are allowed at module level only; a nested one is `DSL007` (nothing needs it;
comprehensions cover the rest). `elif` is sugar for `else:` holding an `if`.

`parse` recovers at the next logical line so one run reports several syntax errors.

## 4. Modules and imports

- A program may import `aesthetic` (and its submodules) and `math`. When compiled from disk via
  `compile_file` (or with explicit user modules via `compile_with_modules`), it may also import
  sandboxed sibling `.py` modules located inside the program's directory (no `..` escape, no
  cycles). Anything else, including `random`, `time`, `datetime`, `os`, is `DSL002`. The prelude
  additionally imports `typing`.
- Modules are `prelude::MODULES` (source) plus the native ones below. `aesthetic` is
  `aesthetic/__init__.py`, whose `from X import a as a` lines are the re-exports (`as` with the
  same name marks one; an import without it is private to that module).
- A program's module-level `scene` binds either a 3D `Scene` (`ae.scene(...)`, checked under the
  32 KiB `MAX_SOURCE` budget) or a 2D/2.5D/3D hybrid `CompScene` (`ae.comp(...)`, compiled to
  `keepframe.scene/3` via `compile_program` / `compile_comp` / `compile_file`, with a 512 KiB
  `MAX_COMP_SOURCE` budget for multi-shot compositions).
- `from aesthetic import _ir` and `from aesthetic import cam as cam`: when the package has no
  attribute of that name, the submodule `aesthetic.<name>` is imported. A submodule is loaded once,
  when first imported. An import cycle is a prelude bug (report it as `DSL001` on the prelude).
- Imports are absolute only. `import aesthetic as ae` binds `ae`; `import aesthetic.geo` binds
  `aesthetic`.
- Native modules:
  - `aesthetic._ir`: §9.1.
  - `math`: `pi`, `radians(float) -> float`, `degrees`, `sin`, `cos`, `tan`, `sqrt`, `floor`, `ceil`,
    `log`, `exp`, `fabs`, `isfinite`. (Only `radians` is used now; the rest are cheap and pure.)
  - `typing`: `Sequence[T]` (§5.1). Nothing else.

## 5. Types

Checking is static and total: a program that passes `check` cannot fail with a type error when it
runs. It may still fail with a runtime error (`DSL003`, §7).

### 5.1 The type language

Annotations are expressions in the subset, read as types; they are never evaluated.

| Written | Meaning |
|---|---|
| `int`, `float`, `bool`, `str`, `None` | the builtin types |
| `X \| Y \| None` | union |
| `tuple[A, B, C]` | fixed-length tuple |
| `tuple[T, ...]` | any length; `...` is a `Symbol` token, allowed only here |
| `Sequence[T]` | a tuple or list of `T`; read-only, covariant |
| `dict[K, V]` | dictionary |
| `type[N]` | the class `N` itself, or a subclass |
| a class name | instances of it and its subclasses |
| a type parameter `N` | see §5.5 |
| a native alias | exactly as §9.1 says |

### 5.2 Subtyping and assignability

`S` is assignable to `T` when:

- `S == T`; or `S` is `Never` (the type of `raise`, §5.6).
- `int` to `float` (a number promotion), and nothing else numeric: **never** `float` to `int`.
- Units are **not** numbers: `float` and `int` are not assignable to `Length`, `Angle`,
  `Duration`, and no unit is assignable to another unit or to a number. This is what makes
  `size=(30, cm(12), cm(30))` an error.
- A class to any of its base classes (`Solid` to `Node`). `Imported` and `Solid` are siblings:
  neither is assignable to the other.
- A union variant class to its union (`Ease` to `Driver`). A native `Wrapper` class (`Rgb`,
  `DisplayRgb`) to itself only: `DisplayRgb` is not `Rgb`.
- `S | S2` to `T` when each member is; `S` to `T | T2` when it is assignable to one member.
- A string literal to a native `Literal` alias when it is one of its tags (`"center"` to `Slot`);
  a `str` that is not a literal never is. The type of the expression `"center"` is
  `Literal["center"]`, so a variable assigned one and used later keeps that (§5.6).
- Tuples are element-wise (`tuple[A, B]` to `tuple[C, D]` when each is); a fixed tuple to
  `tuple[T, ...]` when every element is `T`; a list or tuple to `Sequence[T]` the same way.
- `dict[K, V]` to `dict[K2, V2]` only when equal (it is invariant).

### 5.3 What every expression has

Each expression gets a type. Literals have their own (`1` is `int`, `1.0` is `float`, `"a"` is
`Literal["a"]`, `None`, `True`). A tuple display is a fixed tuple, **except** that `*e` inside it
makes it `tuple[T, ...]` with `T` the join of everything inside. A list display is a list; the
checker needs lists only as a `Sequence`. A dict display is `dict[K, V]` with `K`, `V` the joins.

An **empty** display (`{}`, `[]`, `()`) takes its type from the expected type when there is one
(`parts or {}`, where `parts: dict[str, Material] | None`), and is otherwise an error.

Expected types flow inward through calls, returns and annotated assignments, so
`size=(cm(1), cm(1), cm(1))` is read as a `tuple[Length, Length, Length]` and not widened first.

The **join** of two types is their union; `int | float` is simplified to `float`.

### 5.4 Calls

For a call `f(args)` on a `def`, a class, or a native class:

1. Positional arguments fill `Normal` parameters left to right; leftovers go to `*args` if there
   is one, else it is an error. A `*e` argument expands a tuple or sequence; its length is
   statically known only for fixed tuples, so a `*e` over a `Sequence` fills `*args` or the rest.
2. Keyword arguments name a `Normal` or `KeywordOnly` parameter. Naming one twice, naming one
   that a positional already filled, or an unknown name, is an error.
3. A parameter with no argument needs a default; otherwise it is an error ("missing argument").
4. Every argument is checked for assignability to its parameter's type; a parameter without an
   annotation accepts anything.
5. The result is the declared return type, with type parameters substituted (§5.5); a `def` with no
   return annotation has the type of its returns (inferred, joined).

`**e` in a call is not in the language (`DSL007`).

Findings point at the offending argument's line; `expected` and `actual` are the types
as the program would write them (`Length`, `float`).

### 5.5 Generics

Only functions have type parameters, with an optional bound: `def place_on[N: Node](node: N, on: Node, ...) -> N`.

- At a call, each parameter's type is inferred from the arguments whose declared type mentions it:
  `N` is the (join of the) types of those arguments.
- It must satisfy its bound (`Imported` does not satisfy `S: Solid`; that is the `carve_void` error).
- `type[N]` binds `N` to the class passed (`_make(Solid, ...)`).
- The result substitutes `N`. Inside the function, `N` is an opaque type with its bound's members
  (so `node.replace(...)` and `node.id` work on `S: Solid`), and `Self`-returning methods give `N`.

### 5.6 Flow

The type of a **name** is the type of the last assignment that can reach the use (flow-sensitive;
no declared type per name). `look = ae.presets.playful(...)` then `look = look.replace(...)` is fine;
rebinding to a different type is also fine.

**Narrowing**, exactly these and no others:

| Test | In the true branch | In the false branch |
|---|---|---|
| `if x` / `x if c else y` / `x or y` where `x: T \| None` and `T` is always truthy (a class) | `x: T` | `x: None` |
| `x is None`, `x is not None` | `None` / `T` | `T` / `None` |
| `isinstance(x, C)` where `x`'s type is a union or a base | the matching members | the rest |
| `not t` | swaps the branches | |

Instances of native and user classes are always truthy; a unit is a class, so it is too. A
`float`, `int`, `str`, `tuple`, `list` or `dict` can be falsy, so a truthiness test on
`X | None` for one of those removes `None` in the true branch only (`dict[str, Material] | None`
is `dict[str, Material]` when true and `dict[str, Material] | None` when false).

A branch that ends in `raise` or `return` leaves the code after the `if` with the other branch's
facts (`if not isinstance(kind, _ir.Asset): raise ...` makes `kind: Asset` afterward). The type of
a call that cannot return (`raise`) is `Never`.

`x or y`: the type is the join of `x` narrowed to truthy and `y`. `x and y`: of `x` narrowed to falsy and `y`.

### 5.7 Members

- **Modules:** attribute access reads a name the module defines or re-exports. Unknown is an error.
- **Native classes** (§9.1): fields are readable attributes with their declared types;
  `replace(...)` is a method whose keyword-only parameters are that class's fields, every one
  optional and typed as in the constructor (a list field takes any `Sequence`); it returns the
  receiver's own class (`Self`). So `look.replace(lens=85)` is an error (`int` is not a `Length`)
  and `look.replace(lense=...)` is an error (no such field).
- **Subclasses** (`class Solid(Node)`) add no fields and inherit the constructor and `replace`.
- **Builtins on values** (§9.2): `str.startswith`, `dict.items`.

### 5.8 Checking the prelude

The prelude is checked with the same rules, then its public functions' signatures (annotations
only, never their bodies) are what programs are checked against; this is also what the LLM's
language reference is rendered from (`DslEngine::language`). A body is checked once, with the
module, not again at each call.

### 5.9 The required rejections

`examples/invalid/type_errors.py` marks each line that must be reported (`# error`). The
checker must report **exactly** those lines, all `DSL001`, none more:

| Line | What | Rule |
|---|---|---|
| 6 | `(30, cm(12), cm(30))` for a `tuple[Length, Length, Length]` | §5.2: a number is not a `Length` |
| 8 | `carve_void(bottle: Imported, ...)` | §5.5: `Imported` does not satisfy `Solid` |
| 9 | `.replace(lens=85)` | §5.7: `int` is not a `Length` |
| 10 | `fade("out", bottle, end=0.0, driver=...)` | §5.4: `start` is missing |
| 11 | `.replace(lense=...)` | §5.7: no such field |
| 12 | `DEFAULT.replace(base_color=ae.color.display(...))` | §5.2: `DisplayRgb` is not `Rgb` |
| 13 | `ae.sync(gone, ae.motion.beat(...))` | §5.2: `Beat` is not `Cue` |

## 6. Names and scopes

- A module has one scope. A `def` has a scope of its parameters and the names it assigns; reads
  fall back to the module, then the builtins (§9.2). Names assigned in a function are local to it.
  There is no `global`, so a function cannot rebind a module name.
- A comprehension has its own scope for its targets; it reads the enclosing scopes.
- A module-level name is usable only after the statement that binds it has run (reading one earlier
  is a `DSL001`: "used before assignment"). A `def`'s body may mention names bound later in the
  module, because it runs later (as in Python); the checker accepts it when the name is bound
  somewhere in the module.
- A class body holds only a docstring in this language.
- A name that resolves nowhere is `DSL001` ("unknown name `x`"), with the closest known name in the
  hint when one is near.
- Shadowing a builtin or an import is allowed; the later binding wins.

## 7. Evaluation

`lower` runs the checked program top to bottom, module by module in import order, then reads
`scene`.

**Values:** `None`, `bool`, `int` (`i64`), `float` (`f64`), `str`, tuple, list, dict (insertion
order), instances of native classes and of `class` subclasses, classes, functions, modules.
Equality and ordering are Python's for these; an instance is equal to another of the same class
with equal fields.

**Operators:**

| | |
|---|---|
| `int op int` for `+ - *` | `int`; overflow is `DSL003` |
| `/` | always `float`; division by zero is `DSL003` |
| `**` | `int ** non-negative int` is `int` (overflow `DSL003`); otherwise `float`; a negative base with a fractional exponent is `DSL003`; `0.0 ** -1` is `DSL003` |
| `str + str`, `tuple + tuple` | concatenation |
| unit `+`/`-` same unit; unit `*` and `/` a plain number (`float` or `int`); unary `-` | a unit; `number * unit` too. Nothing else mixes (the checker already refused it). |
| `in` | membership in a str (substring), tuple, list or dict (keys) |
| `a < b` etc. | numbers, or two `str` (by code point), or two tuples (lexicographic) |
| `and`, `or` | return one of their operands, short-circuit |
| truthiness | `None`, `False`, `0`, `0.0`, `""`, empty tuple/list/dict are false; everything else true |

Conversions are never implicit, except the `int` to `float` promotion where a `float` is declared.

**Floats** follow IEEE 754 exactly; the same source gives the same bits on every machine, so use
only correctly-rounded operations and a fixed algorithm for `**` (the prelude uses
`((v + 0.055) / 1.055) ** 2.4`), `math.radians` and friends. A NaN or infinity may exist while the
program runs; it is `DSL006` only if it reaches the IR (§8).

**Budget (`DSL004`):** the run is counted in steps (one per evaluated expression node and per
value an operation walks), call depth, and live value count, never wall-clock time, so a limit
trips at the same place every time; §11 lists the limits.
The numbers are yours to choose; pick them so the examples use a small fraction and a runaway
loop trips in well under a second. A program with a `for` over a finite sequence always ends, so
the limits catch recursion and huge comprehensions.

**Runtime errors (`DSL003`):** `raise e` (the message is `e`'s `str`, class name first:
`ValueError: ...`), arithmetic errors above, an index out of range, a missing dict key, `int("x")`.
Each carries the line of the statement being run when it happened. `raise` takes a call of a
builtin exception class: `ValueError`, `TypeError`, `KeyError`, `IndexError`, `ZeroDivisionError`
(builtins, §9.2).

**No `scene`** at module level after the run is `DSL005`.

**Native classes** (§9.1) at run time: the constructor takes the fields by keyword (a union
variant also its tag implicitly), all of them except optional fields (default `None`) and list
fields (default `()`); `replace` builds a new instance with some fields changed; a list given
for a list field is stored as a tuple. A `Unit` is built from a number: `Length(0.3)`; a `Wrapper`
from its one inner value: `Rgb((r, g, b))`.

## 8. IR generation

`lower` returns the JSON of `scene`; it must be an instance of `aesthetic._ir.Scene` or, for a
program that changes a scene it was given, of `aesthetic._ir.Edits` (`ae.edit`). `compile_on` applies
those to the base they name; a base, node or section it does not have is `IR009`.

| Value | JSON |
|---|---|
| `None` | `null` |
| `bool`, `int`, `float`, `str` | the same; a `float` is written as a JSON float even when whole (`30.0`), an `int` as an integer |
| tuple, list | array |
| dict | not allowed in the IR (a dict never appears in a native field) |
| `Unit`, `Wrapper`, `Alias` instance | its inner value (`Length(0.3)` is `0.3`, `Rgb((a,b,c))` is `[a,b,c]`) |
| `Literal` string | the string |
| class instance | an object of its fields by name; a union variant also has `{tag_key: tag}`, both from `native::Kind::Class { tag }` |

- A `float` that is NaN or infinite is `DSL006`, located at the line that built it when known.
  (`serde_json::Number::from_f64` refuses them; do not turn them into `null`.)
- Key order and `int`/`float` spelling do not matter: `Scene::from_value` reads it and
  `canonical_json` is what is compared and hashed.
- The compiler does not validate the scene's meaning; `from_value` (`IR005` unknown field, `IR006`
  wrong shape) and `validate` (id syntax, uniqueness, supports, carves) do, and
  `aes_dsl::locate` finds the line of a finding that has none by searching the program for its
  `at` id as a string literal.

## 9. Library surface

### 9.1 `aesthetic._ir`

Generated, not written: `native::natives()` and `native::constants()` describe every name; the
doc table in `native.rs` says how each schema shape is read. Summary for the checker:

- **Class** (`Record`, union variant): constructor is keyword-only; fields readable;
  `replace(**some fields)`; frozen. `tag` is only for lowering.
- **Union**: a type, the union of its variant classes. `isinstance(x, Variant)` narrows.
- **Alias** (`NodeId`): the same as `str` everywhere.
- **Unit** (`Length`, `Angle`, `Duration`): `Length(float)`; `+ -` between the same unit, unary `-`,
  `* /` by a number, `number *` it. No comparison needed by the prelude; allow `< <= > >= ==`
  between the same unit.
- **Wrapper** (`Rgb`, `DisplayRgb`): one positional argument of the inner type; never converts.
- **Literal** (`Slot`, `Face`, `Curve`, ...): the type of strings that are one of its tags.
- Field types: `float`, `int`, `bool`, `str`, another native, `T | None`, `tuple[T, ...]` for a list,
  `tuple[T, T, T]` for a fixed array.
- Constants: `IR_VERSION: int`, `NEUTRAL_KELVIN: float`, `DEFAULT_MATERIAL: Material`.

### 9.2 Builtins

| Name | Signature |
|---|---|
| `float(x: int \| float \| str) -> float`, `int(x: int \| float \| str, base: int = 10) -> int` | `int("ff", 16)`; `int(2.7)` truncates toward zero |
| `len(x: str \| tuple \| list \| dict) -> int` | |
| `all(it: Sequence[bool] \| generator) -> bool` | stops at the first false |
| `tuple(it) -> tuple[T, ...]` | from any sequence or generator |
| `sorted(it) -> list[T]` | ascending; comparable elements only; a stable sort |
| `range(stop: int)`, `range(start: int, stop: int, step: int = 1) -> Sequence[int]` | built whole, so its length counts against the element budget |
| `min(...) -> T`, `max(...) -> T` | of two or more values, or of one sequence or generator; the first of equals; no `key` or `default` |
| `abs(x: int \| float) -> int \| float` | the type it is given |
| `round(x: float) -> int`, `round(x: float, ndigits: int) -> float` | half to even, on the exact value; an `int` stays one; `ndigits` from 0 |
| `isinstance(x, C) -> bool` | a class, or a `|`-free tuple of classes |
| `ValueError`, `TypeError`, `KeyError`, `IndexError`, `ZeroDivisionError` | exception classes; `E(msg: str)` |
| `str.startswith(prefix: str) -> bool`, `dict.items() -> Sequence[tuple[K, V]]` | the only methods |

`print`, `zip`, `enumerate`, `sum` do not exist; a program that calls one
gets `DSL001` "unknown name".

## 10. Conformance

`crates/aes-dsl/tests/` is the contract:

- `programs_compile_to_their_goldens`: every program in
  `examples/` and `tests/every_builder.py` compiles to exactly the scene in its golden JSON
  (`examples/golden/<name>.json`, `tests/every_builder.json`). `every_builder.py` calls every public
  prelude function once, so a misimplemented function shows up there.
- `type_checker_rejects_exactly_the_marked_lines`: §5.9.
- Always run: the goldens are valid scenes; every prelude file is loaded; every public prelude
  function is called by `every_builder.py`; the prelude refers only to names that exist in
  `aesthetic._ir`.

`tests/stages.rs` has one row per rule the goldens do not reach: each `DSL007` construct, each
§5.2 case, each narrowing, each §5.4 call error, each operator row, each runtime error and budget.

## 11. Decisions

Left open by this spec and settled in the implementation (2026-12-20):

- Error recovery: the parser resumes at the next line, so a run reports the first error of each
  line; the checker gives an expression it reported the type `Any`, so one mistake is one finding.
- `lower` re-resolves names by running the tree; `check` keeps no table for it. The prelude is
  parsed and checked on every compile; nothing is cached until a measurement asks for it.
- Limits, all `DSL004` unless marked, so that no program can make `compile` crash, hang or
  exhaust memory (2026-12-21):
  - the program: 32 KiB of source (`lib.rs`), which bounds the checker's quadratic parts (each
    `if` copies the names known; about 0.5 s at the limit in a release build). `compile` runs on
    a 256 MiB stack of its own, enough for the deepest recursion the limits below allow in a debug
    build (a release build needs 16 MiB).
  - syntax, `DSL007`: an expression nests at most 100 deep (`parse.rs`), blocks at most 100
    (`lex.rs`).
  - types (`check.rs`): a type kept in a name, a return or a call result has at most 1,000 parts
    and nests at most 100 deep (`x = (x, x)` doubles one); the checker infers a return through at
    most 64 unannotated calls and takes the rest as `Any`; the first 20 unknown names get a "did
    you mean" hint.
  - the run (`eval.rs`): 2,000,000 steps, one per expression evaluated and one per value an
    operation walks (an item iterated, a key compared, a string scanned); calls and generator
    loops 64 deep; 1,000,000 elements built; a value nests at most 100 deep and holds at most
    1,000,000 values written out, a shared part counted each time, since `==`, `<` and lowering
    walk it that way. A generator runs its first iterable when made, as in Python.
- Bidirectional only where §5.3 says (displays, `x or {}`, calls, returns, annotated names).
  String literals widen to `str` in a list or dict built without an expected type, so
  `parts = {"cap": m}` is a `dict[str, Material]`.
- Known ceilings, each marked `ponytail:` in the code: `for` is checked in one pass (no
  fixpoint); `*e` in a call fills only `*args`; a type parameter is inferred from `N` and
  `type[N]` only; a recursive call of a function with no return annotation is `Any`.
