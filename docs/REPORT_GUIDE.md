# Reading report.html

Screenshots of the checkout fixture report (one change set, four scenarios) and of a report with two independent change sets. Numbers match the boxes.

## Change set page

![Annotated change set page](images/report-annotated.png)

1. **Comparison and navigation**: the two commits compared and the mode (merge-base or direct); the link back to the overview and the current change set.
2. **Analysis status and warning**: `complete` or `partial` (hover for reasons); the report contains repository code and values.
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
13. **Explore all functions** (below the scenarios; not in the screenshot yet): one button generates cases for every function on the page and runs them on both versions. The table shows per function how many cases changed the output, the branch, the exception, or stayed unknown (results from `--explore` are shown until you rerun). Click a function to see which input values trigger changes (`10 · 4/4`: all 4 cases with `qty=10` changed) and the cases, with a filter; **Open** loads a case into the editor and runs it.

## Overview page (several change sets)

![Annotated overview page](images/overview-annotated.png)

- **A. Navigation**: always leads back to this overview.
- **B. Columns**: changed symbols, callers, value flow, conditions reached, scenarios.
- **C. One row per independent change set**: click it to open its page.
