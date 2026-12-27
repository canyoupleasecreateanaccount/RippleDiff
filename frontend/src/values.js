// Typed scenario values. JSON alone cannot tell 100 (int) from 100.0
// (float), so values are kept as {type, text} and serialized by hand:
// floats always carry a decimal point or exponent.

export const TYPES = ['float', 'int', 'bool', 'str', 'bytes', 'enum', 'class', 'decimal', 'date', 'datetime', 'timedelta', 'list', 'tuple', 'dict', 'object', 'None'];
const DATE = /^\d{4}-\d{2}-\d{2}$/;
const DATETIME = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(:\d{2}(\.\d{3}|\.\d{6})?)?$/;
const DECIMAL = /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/;
const CONTAINERS = new Set(['list', 'tuple', 'dict', 'object']);
const MAX_STR = 10000;
const ENUM_SYMBOL = /^[A-Za-z_][\w.]*\.[A-Za-z_]\w*$/;
const CLASS_SYMBOL = /^[\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*(\.[\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)+$/u;

export function fromJson(v, source) {
  if (v === null) return { type: 'None', text: '' };
  if (typeof v === 'boolean') return { type: 'bool', text: v ? 'True' : 'False' };
  if (typeof v === 'number') {
    const s = source != null ? String(source) : String(v);
    const isFloat = /[.eE]/.test(s) || (source == null && !Number.isInteger(v));
    return { type: isFloat ? 'float' : 'int', text: s };
  }
  if (v === 'FILL_ME') return { type: 'float', text: '' };
  if (typeof v === 'string') return { type: 'str', text: v };
  if (Array.isArray(v)) return { type: 'list', text: rawJson(v) };
  if (v && typeof v === 'object') {
    const keys = Object.keys(v);
    if (keys.length === 1 && keys[0] === 'enum' && typeof v.enum === 'string') return { type: 'enum', text: v.enum };
    if (keys.length === 1 && keys[0] === 'class' && typeof v.class === 'string' && CLASS_SYMBOL.test(v.class)) return { type: 'class', text: v.class };
    if (keys.length === 1 && keys[0] === 'tuple' && Array.isArray(v.tuple)) return { type: 'tuple', text: rawJson(v.tuple) };
    if (keys.length === 1 && keys[0] === 'bytes' && typeof v.bytes === 'string') return { type: 'bytes', text: v.bytes };
    if (keys.length === 1 && ['decimal', 'date', 'datetime'].includes(keys[0]) && typeof v[keys[0]] === 'string') return { type: keys[0], text: v[keys[0]] };
    if (keys.length === 1 && keys[0] === 'timedelta' && v.timedelta && typeof v.timedelta === 'object') return { type: 'timedelta', text: rawJson(v.timedelta) };
    if (typeof v.object === 'string' && keys.every((k) => k === 'object' || k === 'fields')) return { type: 'object', text: rawJson(v) };
    return { type: 'dict', text: rawJson(v) };
  }
  return { type: 'invalid', text: JSON.stringify(v) };
}

/** JSON text of a value parsed by parseSpec, keeping number source text. */
function rawJson(v) {
  if (v && typeof v === 'object' && '__num' in v) return v.__src ?? String(v.__num);
  if (Array.isArray(v)) return `[${v.map(rawJson).join(', ')}]`;
  if (v && typeof v === 'object') return `{${Object.entries(v).map(([k, x]) => `${JSON.stringify(k)}: ${rawJson(x)}`).join(', ')}}`;
  return JSON.stringify(v);
}

/** Editor value from a reported typed value ({type, repr, text?, symbol?}). */
export function editorValue(v) {
  if (!v || v.type === 'NoneType') return { type: 'None', text: '' };
  if (v.type === 'str') return { type: 'str', text: v.text ?? '' };
  if (v.type === 'enum') return { type: 'enum', text: v.symbol ?? '' };
  if (v.type === 'type' && v.json != null) return { type: 'class', text: JSON.parse(v.json).class };
  if (v.type === 'bytes' && v.json != null) return { type: 'bytes', text: JSON.parse(v.json).bytes };
  if (['decimal', 'date', 'datetime'].includes(v.type)) return { type: v.type, text: v.text ?? '' };
  if (v.type === 'timedelta' && v.json != null) return { type: 'timedelta', text: v.json.replace(/^\{"timedelta":/, '').replace(/\}$/, '') };
  if (CONTAINERS.has(v.type) && v.json != null) {
    // Tuples come as {"tuple": [...]}; the editor shows the list inside.
    const text = v.type === 'tuple' ? v.json.replace(/^\{"tuple":/, '').replace(/\}$/, '') : v.json;
    return { type: v.type, text };
  }
  return { type: v.type, text: v.repr };
}

/** Validation message, or null when the value is valid. */
export function check(value) {
  switch (value.type) {
    case 'int':
      return /^-?\d+$/.test(value.text.trim()) ? null : 'whole number expected';
    case 'float':
      return value.text.trim() !== '' && /^-?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(value.text.trim()) ? null : 'number expected';
    case 'bool':
      return value.text === 'True' || value.text === 'False' ? null : 'True or False';
    case 'str':
      return value.text.length <= MAX_STR ? null : `at most ${MAX_STR} characters`;
    case 'bytes':
      // One character per byte (Latin-1): U+0000..U+00FF.
      return /^[\u0000-\u00ff]*$/.test(value.text) && value.text.length <= MAX_STR ? null : 'characters U+0000..U+00FF, one per byte';
    case 'enum':
      return ENUM_SYMBOL.test(value.text) ? null : 'choose a member';
    case 'class':
      return CLASS_SYMBOL.test(value.text.trim()) ? null : 'full name of a class expected (pkg.module.Class)';
    case 'decimal':
      return DECIMAL.test(value.text.trim()) ? null : 'decimal number expected';
    case 'date':
      return DATE.test(value.text.trim()) ? null : 'YYYY-MM-DD expected';
    case 'datetime':
      return DATETIME.test(value.text.trim()) ? null : 'YYYY-MM-DDTHH:MM:SS expected';
    case 'timedelta': {
      try {
        const parsed = JSON.parse(value.text);
        return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? null : '{"days": ..., "seconds": ...} expected';
      } catch {
        return '{"days": ..., "seconds": ...} expected';
      }
    }
    case 'list':
    case 'tuple':
    case 'dict': {
      let parsed;
      try {
        parsed = JSON.parse(value.text);
      } catch {
        return 'JSON expected';
      }
      if (value.type === 'dict') return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? null : 'JSON object expected';
      if (value.type === 'object') return parsed && typeof parsed.object === 'string' ? null : '{"object": "pkg.Class", "fields": {...}} expected';
      return Array.isArray(parsed) ? null : 'JSON array expected';
    }
    case 'None':
      return null;
    default:
      return 'unsupported value';
  }
}

export function toJsonText(value) {
  const t = value.text.trim();
  switch (value.type) {
    case 'str':
      return JSON.stringify(value.text);
    case 'enum':
      return `{"enum": ${JSON.stringify(t)}}`;
    case 'class':
      return `{"class": ${JSON.stringify(t)}}`;
    case 'bytes':
      return `{"bytes": ${JSON.stringify(value.text)}}`;
    case 'list':
    case 'dict':
    case 'object':
      return t;
    case 'tuple':
      return `{"tuple": ${t}}`;
    case 'decimal':
    case 'date':
    case 'datetime':
      return `{"${value.type}": ${JSON.stringify(t)}}`;
    case 'timedelta':
      return `{"timedelta": ${t}}`;
    case 'int':
      return String(BigInt(t)).replace(/^\+/, '');
    case 'float': {
      const n = Number(t);
      if (!Number.isFinite(n)) throw new Error('finite number expected');
      const s = String(n);
      return /[.eE]/.test(s) ? s : `${s}.0`;
    }
    case 'bool':
      return value.text === 'True' ? 'true' : 'false';
    default:
      return 'null';
  }
}

function mapText(map) {
  const keys = Object.keys(map).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}: ${toJsonText(map[k])}`).join(', ')}}`;
}

/** Scenario JSON text from the editor state. Throws on invalid values. */
export function specToJson(spec, limits) {
  const thenCall = spec.then_call || [];
  const groups = [['input', spec.inputs], ['stub', spec.stubs], ...thenCall.map((m, i) => [`input of call ${i + 1} of the result`, m])];
  for (const [group, map] of groups) {
    for (const [k, v] of Object.entries(map)) {
      const err = check(v);
      if (err) throw new Error(`${group} ${k}: ${err}`);
    }
  }
  const then = thenCall.length ? `,\n  "then_call": [${thenCall.map((m) => `{"inputs": ${mapText(m)}}`).join(', ')}]` : '';
  return `{\n  "scenario_version": "1.0",\n  "id": ${JSON.stringify(spec.id)},\n  "entry": ${JSON.stringify(spec.entry)},\n  "inputs": ${mapText(spec.inputs)},\n  "stubs": ${mapText(spec.stubs)}${then}${limits ? `,\n  "limits": ${JSON.stringify(limits)}` : ''}\n}\n`;
}

/** Parse a scenario file, keeping int/float distinctions where the browser
 * exposes number source text (JSON.parse reviver `context.source`). */
export function parseSpec(text) {
  let obj;
  try {
    obj = JSON.parse(text, function (key, value, ctx) {
      if (typeof value === 'number' && ctx && typeof ctx.source === 'string') return { __num: value, __src: ctx.source };
      return value;
    });
  } catch (e) {
    throw new Error(`invalid JSON: ${e.message}`);
  }
  // Files written before 1.0 say 0.1; the format is the same.
  if (!['1.0', '0.1'].includes(obj?.scenario_version)) throw new Error('scenario_version must be "1.0"');
  for (const extra of ['inputs_before', 'inputs_after', 'stubs_before', 'stubs_after']) {
    if (obj[extra] && Object.keys(obj[extra]).length) throw new Error(`${extra} is not supported in the report editor; run it with --scenario`);
  }
  const conv = (m) => {
    const out = {};
    for (const [k, v] of Object.entries(m || {})) {
      out[k] = v && typeof v === 'object' && '__num' in v ? fromJson(v.__num, v.__src) : fromJson(v);
    }
    return out;
  };
  if (obj.then_call !== undefined && !Array.isArray(obj.then_call)) throw new Error('then_call must be a list');
  const thenCall = (obj.then_call || []).map((c) => conv(c && c.inputs));
  return { id: String(obj.id || 'imported'), entry: String(obj.entry || ''), inputs: conv(obj.inputs), stubs: conv(obj.stubs), then_call: thenCall };
}
