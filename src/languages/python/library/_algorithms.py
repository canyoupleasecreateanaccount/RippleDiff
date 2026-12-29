"""`heapq` and `bisect`: the functions compare the items of the analyzed code
and change the lists it gives them. They ask `<` in the order CPython does.
And `os.path.commonprefix`."""


def _up(heap, first, at):
    item = heap[at]
    while at > first:
        above = (at - 1) >> 1
        if not item < heap[above]:
            break
        heap[at] = heap[above]
        at = above
    heap[at] = item


def _down(heap, at):
    first, end, item = at, len(heap), heap[at]
    child = 2 * at + 1
    while child < end:
        if child + 1 < end and not heap[child] < heap[child + 1]:
            child += 1
        heap[at] = heap[child]
        at = child
        child = 2 * at + 1
    heap[at] = item
    _up(heap, first, at)


def heappush(heap, item, /):
    heap.append(item)
    _up(heap, 0, len(heap) - 1)


def heappop(heap, /):
    if not heap:
        raise IndexError("index out of range")
    last = heap.pop()
    if not heap:
        return last
    first = heap[0]
    heap[0] = last
    _down(heap, 0)
    return first


def heapreplace(heap, item, /):
    if not heap:
        raise IndexError("index out of range")
    first = heap[0]
    heap[0] = item
    _down(heap, 0)
    return first


def heappushpop(heap, item, /):
    if heap and heap[0] < item:
        first = heap[0]
        heap[0] = item
        _down(heap, 0)
        return first
    return item


def heapify(heap, /):
    for at in reversed(range(len(heap) // 2)):
        _down(heap, at)


def nsmallest(n, iterable, key=None):
    return sorted(iterable, key=key)[: max(n, 0)]


def nlargest(n, iterable, key=None):
    return sorted(iterable, key=key, reverse=True)[: max(n, 0)]


def merge(*iterables, key=None, reverse=False):
    heads = []
    for rest in map(iter, iterables):
        for item in rest:
            heads.append([item if key is None else key(item), item, rest])
            break
    while heads:
        best = 0
        for i in range(1, len(heads)):
            x, y = heads[i][0], heads[best][0]
            if y < x if reverse else x < y:
                best = i
        _, item, rest = heads[best]
        yield item
        for item in rest:
            heads[best][:2] = [item if key is None else key(item), item]
            break
        else:
            del heads[best]


def _bounds(a, lo, hi):
    if lo < 0:
        raise ValueError("lo must be non-negative")
    return lo, len(a) if hi is None else hi


def bisect_right(a, x, lo=0, hi=None, *, key=None):
    lo, hi = _bounds(a, lo, hi)
    while lo < hi:
        mid = (lo + hi) // 2
        if x < (a[mid] if key is None else key(a[mid])):
            hi = mid
        else:
            lo = mid + 1
    return lo


def bisect_left(a, x, lo=0, hi=None, *, key=None):
    lo, hi = _bounds(a, lo, hi)
    while lo < hi:
        mid = (lo + hi) // 2
        if (a[mid] if key is None else key(a[mid])) < x:
            lo = mid + 1
        else:
            hi = mid
    return lo


def insort_right(a, x, lo=0, hi=None, *, key=None):
    of = x if key is None else key(x)
    a.insert(bisect_right(a, of, lo, hi, key=key), x)


def insort_left(a, x, lo=0, hi=None, *, key=None):
    of = x if key is None else key(x)
    a.insert(bisect_left(a, of, lo, hi, key=key), x)


def commonprefix(m):
    if not m:
        return ""
    if not isinstance(m[0], (list, tuple)):
        for name in m:
            if not isinstance(name, str):
                kind = type(name).__name__
                raise TypeError(f"expected str, bytes or os.PathLike object, not {kind}")
    first, last = min(m), max(m)
    for i, c in enumerate(first):
        if c != last[i]:
            return first[:i]
    return first
