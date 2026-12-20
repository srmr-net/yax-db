# A shared native XPath and XQuery engine

**Proposed direction.** Build one engine with XPath 3.1 and XQuery 3.1
entry points. Keep Xee available for unsupported XPath queries during the
transition. Track implementation progress in the [roadmap](../TODO.md).

## Why own the evaluator?

Today [the native fast path](../src/native.rs) recognizes a small set of
indexed queries. Other expressions go to [the Xee adapter](../src/xpath.rs),
which builds a separate Xot tree from the snapshot. Reusing a session
amortizes construction, but the tree still consumes memory. Both public
query paths return strings, losing the distinction between a node, its
string value and a typed atomic value.

A native evaluator can navigate mapped 32-byte records using parent
distances and contiguous subtree ranges. It can borrow stored strings,
reuse interned names and consult indexes without copying the whole tree.
XPath and XQuery can share expression evaluation, types, functions and
optimization. XQuery adds constructs such as XML constructors, full FLWOR
expressions, function declarations and modules.

The [10,000-item benchmarks](benchmarks.md#native-xpath-versus-xee-before-attribute-value-indexing)
show where this helps. Before attribute-value indexing, a fresh lookup on
the text fixture took 0.312 ms natively and 18.573 ms through Xee.
Reused counts took 0.033 ms and 4.667 ms respectively. These measurements
cover specialized plans. Benchmark general expressions and peak memory
separately before projecting gains to other workloads.

## Costs and correctness risks

Keeping Xee gives us broader initial coverage and less maintenance.
Owning evaluation means taking responsibility for parsing, diagnostics,
type conversions, numeric precision, Unicode, collations, date arithmetic
and the standard function library. Building those features competes with
storage work. Publish a supported subset and expand it incrementally.

For example, `//book[1]` selects the first book child of each parent,
while `(//book)[1]` selects the first matching book in document order.
Moving the predicate across that boundary changes the result. Test reverse
axes, duplicate removal, namespace bindings, empty sequences, atomization,
effective boolean values and general versus value comparisons explicitly.

## Architecture

Use language-specific entry points and a shared expression grammar. Track
source spans through parsing and distinguish static errors from dynamic
errors. XQuery constructors require lexical modes for XML content and
enclosed expressions.

```text
XPath entry point       XQuery entry point
          \                /
       Lexer and expression parser
                   |
           Shared syntax tree
                   |
            Static analysis
                   |
     Logical plan and optimization
                   |
             Physical plan
                   |
               Evaluator
          /        |         \
    Node table   Indexes   Functions
```

Group these components under `src/query/`. Keep the lexer, parser, AST,
contexts, data model, axes and evaluator shared. Put standard functions
in `functions/` and XQuery-specific clauses, constructors, modules and
updates in `xquery/`. Introduce planning modules as optimizations mature.

### Start with the XPath and XQuery Data Model (XDM)

Represent a result as an ordered sequence of items. An item can be a node,
atomic value or function item, including maps and arrays. Start with
strings, untyped atomic values, booleans, integers, decimals, doubles and
qualified names. Track precision limits explicitly and plan for integers
beyond machine width.

- Identify a stored node by its immutable snapshot and PRE position during
  evaluation. Keep that snapshot alive while results borrow its data.
- Give constructed nodes their own tree identity and local positions.
  Copying a stored node into a constructor creates a distinct node.
- Use database-scoped stable references for persistent targets. Resolve
  them against the expected generation before applying an update.
- Keep the existing string API as a convenience layer over typed results.
  Serialize at the boundary so a query can distinguish a node from text.

The static context resolves names and functions. The dynamic context
carries variable bindings and the focus item, position and size. Preserve
these across nested expressions. Evaluate sequences lazily where ordering,
error behavior and context size permit.

## Example optimization

```xquery
for $book in /books/book
where $book/@isbn = "9781234567890"
return $book/title
```

An exact attribute-value lookup can find candidate attributes. Follow
their parent links, verify the full `/books/book` path, then select each
book's `title` children in document order. Use this plan only when the
index implements the required comparison and collation. Compare its results
with a scan, including duplicate ISBNs and books outside the target path.

Later optimizations can include constant folding, common subexpression
elimination, join selection and compiled plan caching. Keep cached plans
separate from snapshot-specific indexes and include relevant static
context, such as namespace bindings, in cache keys.

## Migration and retirement criteria

1. Build the shared XDM, parser, contexts and typed API. Start a W3C QT3
   test harness and record supported features, failures and skips.
2. Port the existing native paths and expand XPath coverage. Delegate an
   unsupported standalone XPath expression to Xee as a whole. Avoid
   passing stringified intermediate results between engines. Report
   unsupported XQuery features explicitly.
3. Add XQuery constructors, FLWOR clauses, functions and modules. Keep
   updates separate from read evaluation. Translate supported updates
   into [atomic edit batches](transaction-design.md) after validation.
4. Compare native and Xee behavior on their shared subset. Use conformance
   expectations to resolve disagreements. Compare optimized and scan plans
   for result types, order, identity and errors. Measure cold and reused
   queries, allocations and peak memory.
5. Retire the runtime fallback only after the supported public XPath surface
   passes regression tests without it, conformance gaps are documented,
   and performance has been reviewed. Account for the public `XPath` type
   and Xee-specific error variants before changing dependencies. Keep Xee
   available for differential tests while useful.
