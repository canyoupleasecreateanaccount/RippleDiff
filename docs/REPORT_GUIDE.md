# Reading report.html

Screenshots of the checkout fixture report (one change set, four scenarios) and of a report with two independent change sets. Numbers match the boxes.

## Change set page

![Annotated change set page](images/report-annotated.png)

1. **Comparison and navigation**: the two commits compared and the mode (merge-base or direct); the link back to the overview and the current change set.
2. **Analysis status and warning**: `complete` or `partial` (hover for the reasons, and for gaps elsewhere in the repository that cannot reach the change); the report contains repository code and values.
3. **Changed symbols** in this change set, with a status filter. Clicking one selects it for the graph and the callers list.
4. **Callers** of the selected symbol: `proven` (uses the returned value), `none` (only calls it), `unknown` (flow not fully modeled), with a filter. Clicking a caller shows it in the graph and the inspector.
5. **Call changes**: call relations added or removed between the two commits.
6. **Graph toolbar**: Value flow or Callers view; Before, Compare or After; node limit; which scenario's values are shown.
7. **Graph**: in Value flow, where the changed function's returned value goes (assignments, conditions, returns, calls), with scenario values on nodes (`30.0 → 20.0`, `False → True`, `not executed`).
8. **Inspector**: the selected node with its id, location, scenario value and source before and after (highlighted line), plus call evidence.
9. **Saved scenarios** (from `--scenario`) with the case filter "branch changed / output changed".
10. **Scenario editor**: entry function, typed inputs, stubs for calls that cannot be simulated, Run, Export and Import JSON, and the run status.
11. **Comparison of the active scenario**: every node before and after (differences, branches or all), and the assumptions (stubs, defaults).
12. **Sweep**: run the scenario for many values of one input and keep the cases where the branch or the output changed.
13. **Explore all functions** (below the scenarios): generates and runs cases for the functions on the page. The table shows changed returns, branch or exception changes, cases where the versions use outside code differently, equal successful runs, equal exceptions, unknown outcomes, and skipped functions. Each changed case has a confidence (hover for the reason; the filter *high confidence* shows only those), and a line says what differs when both results print alike. *Changed statements run* says how many of the changed statements at least one case ran (hover for the lines no case ran); with 0 the cases do not show what the change does. Functions whose run executes the same code in both versions are listed as *not run*. Click a function to see inputs that trigger changes (`10 · 4/4` means all four cases with `qty=10` changed). **Open** loads that exact case into the scenario editor. CLI `--explore` can also derive inputs for callers from cases that changed a callee's return. Browser exploration generates cases for each selected entry independently. A function the change adds is marked *new code, run alone (nothing to compare)*: the row says in how many cases it returns, raises or is unknown, and which exceptions it raises on which inputs. A skipped row for a changed module or class body lists the changed names with their old and new values and the functions that read them; one for a changed test lists the checks it removed, added or changed and the functions it calls.

## Overview page (several change sets)

![Annotated overview page](images/overview-annotated.png)

- **A. Navigation**: always leads back to this overview.
- **B. Columns**: changed symbols, callers, value flow, conditions reached, scenarios.
- **C. One row per independent change set**: click it to open its page.

## Check with an LLM

The **Check with an LLM** button in the header (not in the screenshots above) opens the text of `verify-prompt.md`, with a **Copy** button. Paste it into an LLM for a second check: it lists the changed symbols, the explored functions whose output, branch or exception differs with sample cases (inputs, stub values, both results), what new functions raise when run alone, what changed module and class bodies and tests change, the functions explored without a difference, and the code of the functions involved in both versions, and asks which findings are real (CPython would give the same results), which look like regressions, and which bugs the findings miss. It holds the CLI's results only, not cases explored in the page, and it contains source code from the repository: share it like the code itself. Where the browser does not allow the clipboard for a file opened from disk, the text is selected for Ctrl+C.
