"""Values at the edges of what the evaluator bounds: ranges at the ends of the 64-bit ints, containers that hold themselves, shared structure, formatting widths, far-apart Decimal exponents."""
import copy
import json
from collections import OrderedDict, defaultdict, deque
from dataclasses import dataclass
from decimal import Decimal


@dataclass
class Node:
    value: int
    next: object


def range_len(a, b, s):
    return len(range(a, b, s))


def range_truth(a, b, s):
    r = range(a, b, s)
    return bool(r), not r


def range_ends(a, b, s):
    r = range(a, b, s)
    return r[0], r[-1]


def range_item(a, b, s, i):
    return range(a, b, s)[i]


def range_has(a, b, s, x):
    return x in range(a, b, s)


def range_slice(a, b, s, lo, hi, step):
    return repr(range(a, b, s)[lo:hi:step])


def range_slice_from(a, b, s, lo):
    return repr(range(a, b, s)[lo:])


def range_items(a, b, s):
    r = range(a, b, s)
    return list(r), list(reversed(r)), sum(r), [x for x in r]


def range_equal(a, b, s, c, d, t):
    return range(a, b, s) == range(c, d, t)


def list_slice(n, lo, step):
    items = list(range(n))
    return items[lo::step], items[::-step], tuple(items)[lo::step], 'abcdefgh'[lo::step]


def holds_itself(x):
    a = [x]
    a.append(a)
    return repr(a), str(a), f"{a}", "%s" % (a,), len(a)


def holds_itself_twice(x):
    a = []
    a.append(a)
    a.append(a)
    return repr(a)


def set_reached_from_itself(x):
    n = Node(x, None)
    s = {1}
    holder = [s]
    t = (holder,)
    holder.append(t)
    return repr(t), repr(holder)


def json_of_itself(x):
    a = [x]
    a.append(a)
    return json.dumps(a)


def json_of_dict_in_itself(x):
    d = {'x': x}
    d['d'] = [d]
    return json.dumps(d)


def json_of_shared(x):
    a = [x]
    return json.dumps([a, a, {'k': a, 'j': (a, a)}])


def dict_holds_itself(x):
    d = {'x': x}
    d['d'] = d
    return repr(d)


def two_lists_hold_each_other(x):
    a = [x]
    b = [a]
    a.append(b)
    return repr(a), repr(b)


def tuple_in_its_list(x):
    a = [x]
    t = (a, a)
    a.append(t)
    return repr(t), repr(a)


def deque_holds_itself(x):
    d = deque([x])
    d.append(d)
    return repr(d)


def defaultdict_holds_itself(x):
    d = defaultdict(list)
    d['k'] = d
    return repr(d)


def ordered_dict_holds_itself(x):
    d = OrderedDict()
    d['k'] = d
    return repr(d)


def dataclass_holds_itself(x):
    n = Node(x, None)
    n.next = n
    return repr(n)


def dataclass_ring(x):
    a = Node(x, None)
    b = Node(x + 1, a)
    a.next = b
    return repr(a)


def shared_is_not_cyclic(x):
    a = [x]
    d = {'k': x}
    return repr([a, a, [a]]), repr((d, d)), repr({'p': a, 'q': a})


def itself_compares(x):
    a = [x]
    a.append(a)
    return a == a, a in a, a.count(a), a.index(a), a is a[1][1]


def deepcopy_keeps_cycles(x):
    a = [x]
    a.append(a)
    b = copy.deepcopy(a)
    return b[1] is b, b is a, len(b), repr(b)


def deepcopy_keeps_sharing(x):
    a = [x]
    b = [a, a]
    c = copy.deepcopy(b)
    c[0].append(2)
    return c[0] is c[1], c, b


def deepcopy_of_tuples(x):
    t = ([x],)
    b = (t, t)
    c = copy.deepcopy(b)
    c[0][0].append(2)
    return c, b


def deepcopy_of_sets(x):
    s = frozenset([x, 2])
    b = [s, s, {x}]
    c = copy.deepcopy(b)
    c[2].add(5)
    return c[0] == c[1], sorted(c[2]), sorted(b[2])


def small_shared_tree(n):
    a = (n,)
    for _ in range(6):
        a = (a, a)
    b = [n]
    for _ in range(6):
        b = [b, b]
    return len(repr(a)), len(repr(b)), a == a, b == copy.deepcopy(b), len({a: 1})


def nested_sixty(n):
    a = [n]
    t = (n,)
    for _ in range(60):
        a = [a]
        t = (t,)
    b = copy.deepcopy(a)
    return repr(a), a == b, len(repr(t)), len({t: 1})


def percent_widths(x):
    return '%5d|%-5d|%05d|%+d|%x|%o|%e|%.3f|%10.4s|%-6s|' % (x, x, x, x, 255, 8, 1.5, 2.0 / 3, 'abcdefgh', 'ab')


def percent_precisions(x):
    return '%.100s' % 'abc', '%.0f' % 2.5, '%.10d' % x, '%8.3d' % x, len('%.200f' % 1.5), '%.30f' % 0.1


def percent_wide(x):
    return len('%500d' % x), len('%-500s' % 'a'), ('%0300d' % x)[-3:]


def padded(x):
    return 'a'.ljust(5, '*'), 'a'.rjust(5), 'a'.center(6, '-'), '7'.zfill(4), '-7'.zfill(4), 'abc'.ljust(1), len('a'.center(900))


def tabs(x):
    return 'a\tb'.expandtabs(4), 'a\tb'.expandtabs(0), '\t'.expandtabs(1), 'ab\tc'.expandtabs(-1), len('\t\t'.expandtabs(400)), 'a\nb\tc'.expandtabs(3)


def replaced(x):
    return 'abab'.replace('a', 'xyz'), 'abab'.replace('', '-'), 'abab'.replace('', '-', 2), 'aaa'.replace('a', '', 2), 'abab'.replace('ab', 'c', 0), ''.replace('', 'z'), 'abc'.replace('', '', 5)


def joined(x):
    return ', '.join(['a', 'b', 'c']), ''.join([]), 'x'.join(['a']), len(('ab' * 50).join(['c'] * 30))


def decimal_far_apart(x):
    return (
        Decimal('1e50') + Decimal('1e-50'),
        Decimal('1e50') - Decimal('1e-50'),
        Decimal('-1e50') + Decimal('1e-50'),
        Decimal('1e-50') - Decimal('1e50'),
        Decimal('1e30') + Decimal('1'),
        Decimal('1e27') + Decimal('1'),
        Decimal('5e28') + Decimal('5'),
        Decimal('1e28') - Decimal('0.5'),
        Decimal('1e29') - Decimal('0.5'),
        Decimal('1e29') - Decimal('0.6'),
        Decimal('123456789012345678901234567890') + Decimal('1e-10'),
        Decimal('0') + Decimal('1e-50'),
        Decimal('1e50') + Decimal('0'),
        Decimal('1e50') + Decimal('0e-50'),
    )


def decimal_far_compare(x):
    return (
        Decimal('1e999') > Decimal('1e-999'),
        Decimal('-1e999') < Decimal('1e-999'),
        Decimal('1e999') == Decimal('10e998'),
        Decimal('1e-999') < Decimal('0'),
        max(Decimal('1e400'), Decimal('9e399')),
        sorted([Decimal('1e5'), Decimal('100000'), Decimal('-1e-5'), Decimal('99999.9')]),
    )


def decimal_far_quantize(x):
    return Decimal('1e20').quantize(Decimal('1')), Decimal('1.5e3').quantize(Decimal('1e2')), int(Decimal('1e18')), int(Decimal('-1234567890123456789.9'))


def decimal_quantize_too_wide(x):
    return Decimal('1e40').quantize(Decimal('1'))


def decimal_format_wide(x):
    return format(Decimal('1e30'), '.2f'), format(Decimal('1.5e-10'), '.3f'), len(format(Decimal('1e200'), '.1f'))


CASES = [
    ('range_len', [-9223372036854775808, 9223372036854775807, 1]),
    ('range_len', [-9223372036854775808, 9223372036854775807, 9223372036854775807]),
    ('range_len', [-9223372036854775808, 9223372036854775807, 2]),
    ('range_len', [9223372036854775807, -9223372036854775808, -1]),
    ('range_len', [9223372036854775807, -9223372036854775808, -9223372036854775808]),
    ('range_len', [9223372036854775807, -9223372036854775808, -9223372036854775807]),
    ('range_len', [0, 9223372036854775807, 1]),
    ('range_len', [-1, 9223372036854775807, 1]),
    ('range_len', [-9223372036854775808, 0, 1]),
    ('range_len', [-9223372036854775808, -1, 1]),
    ('range_len', [-9223372036854775808, -9223372036854775808, 1]),
    ('range_len', [9223372036854775807, 9223372036854775807, 1]),
    ('range_len', [-9223372036854775808, 9223372036854775807, -1]),
    ('range_len', [9223372036854775802, 9223372036854775807, 2]),
    ('range_len', [-9223372036854775803, -9223372036854775808, -2]),
    ('range_len', [0, 10, 9223372036854775807]),
    ('range_len', [0, -10, -9223372036854775808]),
    ('range_truth', [-9223372036854775808, 9223372036854775807, 1]),
    ('range_truth', [9223372036854775807, -9223372036854775808, 1]),
    ('range_truth', [9223372036854775807, -9223372036854775808, -9223372036854775808]),
    ('range_ends', [-9223372036854775808, 9223372036854775807, 1]),
    ('range_ends', [-9223372036854775808, 9223372036854775807, 9223372036854775807]),
    ('range_ends', [9223372036854775807, -9223372036854775808, -1]),
    ('range_ends', [9223372036854775807, -9223372036854775808, -9223372036854775808]),
    ('range_ends', [-9223372036854775808, 9223372036854775807, 3]),
    ('range_ends', [9223372036854775807, -9223372036854775808, -7]),
    ('range_ends', [9223372036854775807, -9223372036854775808, 1]),
    ('range_item', [-9223372036854775808, 9223372036854775807, 1, 9223372036854775807]),
    ('range_item', [-9223372036854775808, 9223372036854775807, 1, -9223372036854775808]),
    ('range_item', [-9223372036854775808, 9223372036854775807, 1, -1]),
    ('range_item', [-9223372036854775808, 9223372036854775807, 9223372036854775807, 2]),
    ('range_item', [-9223372036854775808, 9223372036854775807, 9223372036854775807, 3]),
    ('range_item', [-9223372036854775808, 9223372036854775807, 9223372036854775807, -3]),
    ('range_item', [-9223372036854775808, 9223372036854775807, 9223372036854775807, -4]),
    ('range_item', [9223372036854775807, -9223372036854775808, -9223372036854775808, 1]),
    ('range_item', [9223372036854775807, -9223372036854775808, -9223372036854775808, 2]),
    ('range_item', [0, 9223372036854775807, 1, 9223372036854775806]),
    ('range_item', [0, 9223372036854775807, 1, 9223372036854775807]),
    ('range_item', [0, 5, 1, -9223372036854775808]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 1, 9223372036854775807]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 1, 9223372036854775806]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 1, -9223372036854775808]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 2, 9223372036854775806]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 2, 9223372036854775805]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 9223372036854775807, -1]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 9223372036854775807, 9223372036854775806]),
    ('range_has', [-9223372036854775808, 9223372036854775807, 9223372036854775807, 0]),
    ('range_has', [9223372036854775807, -9223372036854775808, -9223372036854775808, 9223372036854775807]),
    ('range_has', [9223372036854775807, -9223372036854775808, -9223372036854775808, -1]),
    ('range_has', [9223372036854775807, -9223372036854775808, -2, -9223372036854775807]),
    ('range_has', [9223372036854775807, -9223372036854775808, -2, -9223372036854775808]),
    ('range_has', [9223372036854775807, -9223372036854775808, -3, 1]),
    ('range_slice', [-9223372036854775808, 9223372036854775807, 1, 1, 5, 2]),
    ('range_slice', [-9223372036854775808, 9223372036854775807, 1, -5, None, 2]),
    ('range_slice', [-9223372036854775808, 9223372036854775807, 1, None, None, 9223372036854775807]),
    ('range_slice', [9223372036854775807, -9223372036854775808, -1, None, 3, 1]),
    ('range_slice', [9223372036854775807, -9223372036854775808, -1, -3, None, 1]),
    ('range_slice', [0, 10, 1, None, None, 9223372036854775807]),
    ('range_slice', [0, 10, 1, None, None, -9223372036854775808]),
    ('range_slice', [0, 10, 3, -9223372036854775808, 9223372036854775807, 2]),
    ('range_slice', [0, 10, 3, 9223372036854775807, -9223372036854775808, -2]),
    ('range_slice_from', [-9223372036854775808, 9223372036854775807, 1, 9223372036854775807]),
    ('range_slice_from', [-9223372036854775808, 9223372036854775807, 1, -9223372036854775808]),
    ('range_slice_from', [-9223372036854775808, 9223372036854775807, 1, -2]),
    ('range_slice_from', [0, 9223372036854775807, 1, 9223372036854775805]),
    ('range_items', [9223372036854775804, 9223372036854775807, 1]),
    ('range_items', [9223372036854775807, 9223372036854775803, -1]),
    ('range_items', [-9223372036854775808, -9223372036854775804, 1]),
    ('range_items', [-9223372036854775805, -9223372036854775808, -1]),
    ('range_items', [-9223372036854775808, 9223372036854775807, 9223372036854775807]),
    ('range_items', [9223372036854775807, -9223372036854775808, -9223372036854775808]),
    ('range_items', [9223372036854775807, -9223372036854775808, -9223372036854775807]),
    ('range_items', [9223372036854775797, 9223372036854775807, 4]),
    ('range_items', [-9223372036854775798, -9223372036854775808, -4]),
    ('range_items', [-2, 3, 1]),
    ('range_equal', [-9223372036854775808, 9223372036854775807, 9223372036854775807, -9223372036854775808, 9223372036854775806, 9223372036854775807]),
    ('range_equal', [9223372036854775807, 9223372036854775807, 1, -9223372036854775808, -9223372036854775808, -1]),
    ('range_equal', [9223372036854775805, 9223372036854775807, 1, 9223372036854775805, 9223372036854775807, 5]),
    ('range_equal', [9223372036854775805, 9223372036854775807, 2, 9223372036854775805, 9223372036854775806, 5]),
    ('list_slice', [8, 1, 9223372036854775807]),
    ('list_slice', [8, 0, 9223372036854775807]),
    ('list_slice', [8, 7, 9223372036854775807]),
    ('list_slice', [8, -1, 9223372036854775807]),
    ('list_slice', [8, 3, 9223372036854775806]),
    ('list_slice', [8, 2, 3]),
    ('holds_itself', [1]),
    ('holds_itself_twice', [1]),
    ('dict_holds_itself', [1]),
    ('set_reached_from_itself', [1]),
    ('json_of_itself', [1]),
    ('json_of_dict_in_itself', [1]),
    ('json_of_shared', [1]),
    ('two_lists_hold_each_other', [1]),
    ('tuple_in_its_list', [1]),
    ('deque_holds_itself', [1]),
    ('defaultdict_holds_itself', [1]),
    ('ordered_dict_holds_itself', [1]),
    ('dataclass_holds_itself', [1]),
    ('dataclass_ring', [1]),
    ('shared_is_not_cyclic', [1]),
    ('itself_compares', [1]),
    ('deepcopy_keeps_cycles', [1]),
    ('deepcopy_keeps_sharing', [1]),
    ('deepcopy_of_tuples', [1]),
    ('deepcopy_of_sets', [1]),
    ('small_shared_tree', [1]),
    ('nested_sixty', [1]),
    ('percent_widths', [42]),
    ('percent_widths', [-7]),
    ('percent_precisions', [42]),
    ('percent_precisions', [-7]),
    ('percent_wide', [42]),
    ('padded', [1]),
    ('tabs', [1]),
    ('replaced', [1]),
    ('joined', [1]),
    ('decimal_far_apart', [1]),
    ('decimal_far_compare', [1]),
    ('decimal_far_quantize', [1]),
    ('decimal_quantize_too_wide', [1]),
    ('decimal_format_wide', [1]),
]
