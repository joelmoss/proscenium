// Benchmark only. Two synthetic React apps share one component library and use only part of it. React
// stays outside the bundle: logical ESM modules delegate to the installed copy in the host realm.
import assert from 'node:assert/strict'
import { createContext, runInContext } from 'node:vm'
import React from 'react'
import runtime from 'react/jsx-runtime'
import server from 'react-dom/server'

// Appears only inside functions which neither app can reach, so a shaken bundle must not contain it.
export const marker = 'flyrail-never-rendered'

const iconNames = `Cup Mug Alarm Anchor Archive Arrow Badge Bank Basket Battery Bell Bike Book Bookmark Box Brush Bug
  Calendar Camera Chart Check Clock Cloud Code Compass Copy Crown Database Door Download Edit Eye Feather File Filter
  Flag Folder Gift Globe Hammer Heart Home Image Key Lamp Layers Leaf Link List Lock Mail Map Menu Moon Music Package
  Pause Phone Pin Play Plug Printer Rocket Save Search Send Shield Star Sun Table Tag Trash Truck User Wallet Zap`.split(/\s+/)

const library = {
  react: `
export const Component = HostReact.Component;
export function createContext(value) { return HostReact.createContext(value); }
export function forwardRef(render) { return HostReact.forwardRef(render); }
export function memo(type, compare) { return HostReact.memo(type, compare); }
export function useCallback(callback, inputs) { return HostReact.useCallback(callback, inputs); }
export function useContext(context) { return HostReact.useContext(context); }
export function useEffect(effect, inputs) { return HostReact.useEffect(effect, inputs); }
export function useMemo(create, inputs) { return HostReact.useMemo(create, inputs); }
export function useReducer(reducer, value, init) { return HostReact.useReducer(reducer, value, init); }
export function useRef(value) { return HostReact.useRef(value); }
export function useState(value) { return HostReact.useState(value); }
export function useSyncExternalStore(subscribe, get, getServer) {
  return HostReact.useSyncExternalStore(subscribe, get, getServer);
}
`,
  'react/jsx-runtime': `
export const Fragment = HostRuntime.Fragment;
export function jsx(type, props, key) { return HostRuntime.jsx(type, props, key); }
export function jsxs(type, props, key) { return HostRuntime.jsxs(type, props, key); }
`,
  'lib/store.js': `
import { useReducer, useSyncExternalStore } from 'react';

export function createStore(initial) {
  let state = initial;
  const listeners = new Set();
  return {
    get: () => state,
    update(change) {
      state = { ...state, ...change(state) };
      for (const listener of listeners) listener(state);
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

export const useStore = store => useSyncExternalStore(store.subscribe, store.get, store.get);

export function createHistory(store, limit = 50) {
  const past = [store.get()];
  store.subscribe(state => {
    past.push(state);
    if (past.length > limit) past.shift();
  });
  return { undo: () => store.update(() => past.pop()), size: () => past.length };
}

export const useToggle = (initial = false) => useReducer(value => !value, initial);
`,
  'lib/formats.js': `
const formats = new Map();

export function registerFormat(name, format) {
  formats.set(name, format);
  log.push(\`format:\${name}\`);
}

export const format = (name, value) => formats.get(name)(value);

export function formatBytes(bytes) {
  const units = ['B', 'KB', 'MB', 'GB'];
  let index = 0;
  while (bytes >= 1024 && index < units.length - 1) {
    bytes /= 1024;
    index++;
  }
  return \`\${bytes.toFixed(1)} \${units[index]}\`;
}

export const formatRange = (name, low, high) => [low, high].map(value => format(name, value)).join(' to ');
`,
  'lib/collections.js': `
export function groupBy(items, select) {
  const groups = {};
  for (const item of items) (groups[select(item)] ??= []).push(item);
  return groups;
}

export function chunk(items, size) {
  const chunks = [];
  for (let i = 0; i < items.length; i += size) chunks.push(items.slice(i, i + size));
  return chunks;
}

export const partition = (items, test) => [items.filter(test), items.filter(item => !test(item))];
export const sortBy = (items, select) =>
  [...items].sort((a, b) => (select(a) < select(b) ? -1 : select(a) > select(b) ? 1 : 0));
export const classes = (...names) => names.filter(Boolean).join(' ');
`,
  'lib/ui/index.js': `
export * from './theme.jsx';
export * from './primitives.jsx';
export { Dialog, Tooltip, Toast } from './overlays.jsx';
export { Table, DataGrid, Pagination } from './data.jsx';
export * from './charts.jsx';
export * from './icons.jsx';
export { LegacyBanner as Banner } from './legacy.jsx';
`,
  'lib/ui/theme.jsx': `
import { createContext, useContext, useMemo } from 'react';

export const ThemeContext = /* @__PURE__ */ createContext('light');
export const DensityContext = /* @__PURE__ */ createContext({ density: 'normal' });

export function DensityProvider({ density, children }) {
  const value = useMemo(() => ({ density }), [density]);
  return <DensityContext.Provider value={value}>{children}</DensityContext.Provider>;
}

export const useDensity = () => useContext(DensityContext).density;
`,
  'lib/ui/primitives.jsx': `
import { forwardRef, useContext } from 'react';
import { classes } from '../collections.js';
import { ThemeContext } from './theme.jsx';

export function Stack({ as: Tag = 'div', gap = 1, children }) {
  return <Tag className={\`stack gap-\${gap}\`}>{children}</Tag>;
}

export function Badge({ tone = 'neutral', children }) {
  const theme = useContext(ThemeContext);
  return <span className={classes('badge', \`badge-\${tone}\`)} data-theme={theme}>{children}</span>;
}

export function Card({ title, footer, children }) {
  return (
    <section className="card">
      <h2>{title}</h2>
      {children}
      {footer && <footer>{footer}</footer>}
    </section>
  );
}

export function Button({ tone = 'primary', children, ...rest }) {
  return <button type="button" className={classes('button', \`button-\${tone}\`)} {...rest}>{children}</button>;
}

export const TextField = /* @__PURE__ */ forwardRef(function TextField({ label, error, ...rest }, ref) {
  return (
    <label className={classes('field', error && 'field-invalid')}>
      {label}
      <input ref={ref} type="text" {...rest} />
      {error && <em role="alert">{error}</em>}
    </label>
  );
});

export function Avatar({ name, size = 32 }) {
  const initials = name.split(' ').map(part => part[0]).join('');
  return <span className="avatar" style={{ width: size, height: size }}>{initials}</span>;
}
`,
  'lib/ui/overlays.jsx': `
import { Component, useCallback, useEffect, useRef, useState } from 'react';
import { useToggle } from '../store.js';
import { Button, Card } from './primitives.jsx';

export function Dialog({ title, onClose, children }) {
  const element = useRef(null);
  const close = useCallback(event => event.key === 'Escape' && onClose(), [onClose]);
  useEffect(() => element.current.focus(), []);
  return (
    <div ref={element} role="dialog" tabIndex={-1} onKeyDown={close}>
      <Card title={title} footer={<Button onClick={onClose}>Close</Button>}>{children}</Card>
    </div>
  );
}

export function Tooltip({ text, children }) {
  const [open, toggle] = useToggle();
  const [id] = useState(() => \`tooltip-\${text.length}\`);
  return (
    <span aria-describedby={id} onMouseEnter={toggle} onMouseLeave={toggle}>
      {children}
      {open && <span id={id} role="tooltip">{text}</span>}
    </span>
  );
}

export class Toast extends Component {
  state = { visible: true };
  componentDidMount() {
    this.timer = setTimeout(() => this.setState({ visible: false }), this.props.delay);
  }
  componentWillUnmount() {
    clearTimeout(this.timer);
  }
  render() {
    return this.state.visible ? <output className="toast">{this.props.children}</output> : null;
  }
}
`,
  'lib/ui/data.jsx': `
import { useMemo, useState } from 'react';
import { chunk, sortBy } from '../collections.js';
import { formatRange } from '../formats.js';
import { Button } from './primitives.jsx';

export function Table({ columns, rows, rowKey }) {
  return (
    <table>
      <thead>
        <tr>{columns.map(({ key, label }) => <th key={key}>{label}</th>)}</tr>
      </thead>
      <tbody>
        {rows.map(row => (
          <tr key={row[rowKey]}>
            {columns.map(({ key, render = value => value[key] }) => <td key={key}>{render(row)}</td>)}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function Pagination({ page, pages, onChange }) {
  return (
    <nav aria-label="Pages">
      <Button disabled={page === 0} onClick={() => onChange(page - 1)}>Previous</Button>
      {formatRange('text', page + 1, pages)}
      <Button disabled={page + 1 === pages} onClick={() => onChange(page + 1)}>Next</Button>
    </nav>
  );
}

export function DataGrid({ rows, size = 20, ...rest }) {
  const [page, setPage] = useState(0);
  const [order, setOrder] = useState(rest.rowKey);
  const pages = useMemo(() => chunk(sortBy(rows, row => row[order]), size), [rows, order, size]);
  return (
    <div className="grid" data-empty="${marker}">
      <Button onClick={() => setOrder(rest.rowKey)}>Reset order</Button>
      <Table {...rest} rows={pages[page] ?? []} />
      <Pagination page={page} pages={pages.length} onChange={setPage} />
    </div>
  );
}
`,
  'lib/ui/charts.jsx': `
import { memo } from 'react';

const scale = (points, height) => {
  const top = Math.max(...points);
  return points.map(point => height - point / top * height);
};

export function Sparkline({ points, height = 10 }) {
  const line = scale(points, height).map((y, i) => \`\${i * 10},\${y}\`).join(' ');
  return <svg className="sparkline"><polyline points={line} /></svg>;
}

export const BarChart = /* @__PURE__ */ memo(function BarChart({ points, height = 100 }) {
  return (
    <svg className="bars" height={height}>
      {scale(points, height).map((y, i) => <rect key={i} x={i * 12} y={y} width={10} height={height - y} />)}
    </svg>
  );
});

export function Donut({ value, total }) {
  const angle = value / total * Math.PI * 2;
  const end = [Math.sin(angle), -Math.cos(angle)].map(n => (n * 40 + 50).toFixed(2)).join(' ');
  return <svg viewBox="0 0 100 100"><path d={\`M50 10A40 40 0 \${angle > Math.PI ? 1 : 0} 1 \${end}\`} /></svg>;
}
`,
  'lib/ui/icons.jsx': `
function Icon({ path, ...rest }) {
  return <svg className="icon" viewBox="0 0 24 24" aria-hidden="true" {...rest}><path d={path} /></svg>;
}

${iconNames.map((name, i) => `export const ${name}Icon = props => <Icon {...props} path="M${i % 20} ${i * 7 % 20}h${
    i % 9 + 2}v${i % 5 + 2}z" />;`).join('\n')}
`,
  // The barrel imports this module, so its effect must stay although its component is never used.
  'lib/ui/legacy.jsx': `
import { Stack } from './primitives.jsx';

log.push('legacy:ready');

const describe = version => \`${marker} since \${version}\`;

export function LegacyBanner({ version = 1, children }) {
  return <Stack as="aside"><b>{describe(version)}</b>{children}</Stack>;
}
`,
}

const inbox = {
  'app/entry.jsx': `
import './setup/formats.js';
import './setup/audit.js';
import './panels/summary.jsx';
import './panels/tickets.jsx';
import { commands } from './state/commands.js';
import { App } from './App.jsx';

log.push(\`entry:\${commands.size}\`);

export const run = (name, ...args) => commands.get(name)(...args);
export { App };
`,
  'app/App.jsx': `
import { useStore } from '../lib/store.js';
import { Stack, ThemeContext } from '../lib/ui/index.js';
import { panels } from './panels/registry.js';
import { store } from './state/store.js';

export function App({ user }) {
  const state = useStore(store);
  return (
    <ThemeContext.Provider value={user.theme}>
      <Stack as="main" gap={2}>
        <h1>Inbox for {user.name}</h1>
        {panels().map(({ name, Panel }) => <Panel key={name} state={state} />)}
      </Stack>
    </ThemeContext.Provider>
  );
}
`,
  'app/setup/formats.js': `
import { registerFormat } from '../../lib/formats.js';

registerFormat('minutes', value => (value < 60 ? \`\${value}m\` : \`\${Math.floor(value / 60)}h \${value % 60}m\`));
`,
  'app/setup/audit.js': `
import { isOpen, store } from '../state/store.js';

store.subscribe(({ tickets }) => log.push(\`open:\${tickets.filter(isOpen).length}\`));
`,
  'app/state/store.js': `
import { createHistory, createStore } from '../../lib/store.js';

export const store = createStore({
  filter: 'open',
  tickets: [
    { id: 1, title: 'Printer on fire', status: 'open', minutes: 30, owner: 'ada' },
    { id: 2, title: 'Reset "admin" password', status: 'closed', minutes: 5, owner: 'lin' },
    { id: 3, title: 'Slow & noisy fan', status: 'open', minutes: 90, owner: 'ada' },
  ],
});

export const isOpen = ticket => ticket.status === 'open';
export const startHistory = () => createHistory(store, 10);
`,
  'app/state/commands.js': `
export const commands = new Map();
export const command = (name, handler) => { commands.set(name, handler); };
export const describeCommands = () => [...commands.keys()].map(name => \`/\${name}\`).join(' ');
`,
  'app/panels/registry.js': `
const entries = [];

export function registerPanel(name, Panel, order) {
  entries.push({ name, Panel, order });
  entries.sort((a, b) => a.order - b.order);
  log.push(\`panel:\${name}\`);
}

export const panels = () => entries;
export const removePanel = name => entries.splice(entries.findIndex(entry => entry.name === name), 1);
`,
  'app/panels/summary.jsx': `
import { groupBy } from '../../lib/collections.js';
import { format } from '../../lib/formats.js';
import { Badge, Card } from '../../lib/ui/index.js';
import { isOpen } from '../state/store.js';
import { registerPanel } from './registry.js';

const Owners = ({ tickets }) => (
  <>
    {Object.entries(groupBy(tickets, ticket => ticket.owner)).map(([owner, own]) => (
      <span key={owner}>{owner}: {own.length}</span>
    ))}
  </>
);

function Summary({ state }) {
  const open = state.tickets.filter(isOpen);
  const minutes = open.reduce((sum, ticket) => sum + ticket.minutes, 0);
  return (
    <Card title="Summary" footer={<Owners tickets={open} />}>
      <Badge>{open.length} open</Badge>
      <p>{format('minutes', minutes)} left</p>
    </Card>
  );
}

registerPanel('summary', Summary, 2);
`,
  'app/panels/tickets.jsx': `
import { memo, useMemo } from 'react';
import { format } from '../../lib/formats.js';
import { Badge, Card, DataGrid, Dialog } from '../../lib/ui/index.js';
import { command } from '../state/commands.js';
import { store } from '../state/store.js';
import { registerPanel } from './registry.js';

let closed = 0;

command('close', id => {
  store.update(({ tickets }) => ({
    tickets: tickets.map(ticket => (ticket.id === id ? { ...ticket, status: 'closed' } : ticket)),
  }));
  return ++closed;
});
command('filter', filter => store.update(() => ({ filter })));

const visible = ({ tickets, filter }) =>
  (filter === 'all' ? tickets : tickets.filter(ticket => ticket.status === filter));

const Row = memo(function Row({ id, title, status, minutes }) {
  return <li id={\`ticket-\${id}\`}><b>{title}</b> <Badge tone={status}>{format('minutes', minutes)}</Badge></li>;
});

function Tickets({ state }) {
  const rows = useMemo(() => visible(state), [state]);
  return (
    <Card title="Tickets">
      {rows.length ? <ul>{rows.map(ticket => <Row key={ticket.id} {...ticket} />)}</ul> : <p>Nothing here</p>}
    </Card>
  );
}

export function ArchiveDialog({ tickets, onClose }) {
  return (
    <Dialog title="${marker}" onClose={onClose}>
      <DataGrid rows={tickets} rowKey="id" columns={[{ key: 'title', label: 'Title' }]} />
    </Dialog>
  );
}

registerPanel('tickets', Tickets, 1);
`,
}

const shop = {
  'shop/entry.jsx': `
import './setup.js';
import './locales/en.js';
import './locales/fr.js';
import { discounts } from './discount.js';
import './persist.js';
import { App, BuyButton } from './App.jsx';
import { products } from './cart.js';
import { setLocale } from './locale.js';

log.push('entry');

// Reach the handler as a click would, without a DOM.
export const press = sku => BuyButton(products.find(product => product.sku === sku)).props.onClick();
export { App, discounts, setLocale };
`,
  'shop/setup.js': `
import { registerFormat } from '../lib/formats.js';

registerFormat('money', cents => '$' + (cents / 100).toFixed(2));
`,
  'shop/locale.js': `
const messages = new Map();
let current = 'en';

export function addMessages(locale, entries) {
  messages.set(locale, { ...messages.get(locale), ...entries });
  log.push(\`locale:\${locale}\`);
}

export const setLocale = locale => { current = locale; };
export const t = (key, values = {}) =>
  (messages.get(current)?.[key] ?? key).replace(/\\{(\\w+)\\}/g, (_, name) => values[name]);

export function detectLocale(accepted) {
  return accepted.split(',').map(part => part.split(';')[0].trim()).find(locale => messages.has(locale)) ?? 'en';
}
`,
  'shop/locales/en.js': `
import { addMessages } from '../locale.js';

addMessages('en', { title: '{count} products', buy: 'Add {name}', empty: 'Your cart is empty', total: 'Total' });
`,
  'shop/locales/fr.js': `
import { addMessages } from '../locale.js';

addMessages('fr', { title: '{count} produits', buy: 'Ajouter {name}', empty: 'Votre panier est vide', total: 'Montant' });
`,
  'shop/cart.js': `
import { createStore } from '../lib/store.js';

const rules = [];

export const products = [
  { sku: 'tea', name: 'Tea', price: 450, trend: [1, 4, 2] },
  { sku: 'mug', name: 'Mug', price: 1200, trend: [3, 3, 6] },
];
export const cart = createStore({ lines: {} });
export const addRule = rule => { rules.push(rule); };

export function add(sku, by = 1) {
  cart.update(({ lines }) => ({ lines: { ...lines, [sku]: (lines[sku] ?? 0) + by } }));
}

export function total(lines) {
  const sum = products.reduce((cents, { sku, price }) => cents + price * (lines[sku] ?? 0), 0);
  return rules.reduce((cents, rule) => rule(cents), sum);
}

export function exportCart() {
  const rows = Object.entries(cart.get().lines).map(entry => entry.join(','));
  return ['${marker}', ...rows].join(';');
}
`,
  'shop/discount.js': `
import { addRule } from './cart.js';

let used = 0;
addRule(cents => {
  if (cents < 2000) return cents;
  used += 1;
  return Math.round(cents * 0.9);
});
log.push('rule:discount');

export const discounts = () => used;
export const resetDiscounts = () => { used = 0; };
`,
  'shop/persist.js': `
import { cart } from './cart.js';

cart.subscribe(({ lines }) => log.push(JSON.stringify(lines)));
`,
  'shop/App.jsx': `
import { Component } from 'react';
import { format } from '../lib/formats.js';
import { useStore } from '../lib/store.js';
import {
  Badge, Button, Card, CupIcon, Dialog, GiftIcon, MugIcon, Sparkline, Stack, Table,
} from '../lib/ui/index.js';
import { add, cart, products, total } from './cart.js';
import { t } from './locale.js';

const icons = { tea: CupIcon, mug: MugIcon };

export const BuyButton = ({ sku, name }) => <Button onClick={() => add(sku)}>{t('buy', { name })}</Button>;

const columns = [
  { key: 'name', label: 'Product', render({ sku, name }) {
    const Icon = icons[sku];
    return <><Icon />{name}</>;
  } },
  { key: 'price', label: 'Price', render: ({ price }) => format('money', price) },
  { key: 'trend', label: 'Trend', render: ({ trend }) => <Sparkline points={trend} /> },
  { key: 'sku', label: 'Code' },
  { key: 'buy', label: 'Buy', render: product => <BuyButton {...product} /> },
];

class Total extends Component {
  static defaultProps = { label: 'total' };
  render() {
    const { label, cents } = this.props;
    return <strong>{t(label)}: {format('money', cents)}</strong>;
  }
}

export function App() {
  const { lines } = useStore(cart);
  const count = Object.values(lines).reduce((sum, quantity) => sum + quantity, 0);
  return (
    <Stack gap={3}>
      <h1>{t('title', { count: products.length })}</h1>
      <Table columns={columns} rows={products} rowKey="sku" />
      <Card title="Cart" footer={<Badge tone="info">{count}</Badge>}>
        {count ? <Total cents={total(lines)} /> : <p>{t('empty')}</p>}
      </Card>
    </Stack>
  );
}

export function GiftWrap({ onClose }) {
  return <Dialog title="Gift wrap" onClose={onClose}><GiftIcon /><p>${marker}</p></Dialog>;
}
`,
}

// The file trial resolves exact paths. Use a root entry and avoid a file called
// `react` occupying the directory that contains the automatic JSX runtime.
function list(files) {
  const entry = Object.keys(files)[0]
  return [
    { path: 'entry.js', source: `export * from './${entry}'` },
    ...Object.entries(files).map(([path, source]) => ({
      path: path === 'react' ? 'react.js' : path,
      source: source.replaceAll("from 'react'", "from 'react.js'"),
    })),
  ]
}

function execute(code) {
  const log = []
  const context = createContext({ log, HostReact: React, HostRuntime: runtime })
  runInContext(code, context, { filename: 'bundle.js', timeout: 5000 })
  const bundle = runInContext('FlyrailBundle', context)
  const render = props => server.renderToStaticMarkup(React.createElement(bundle.App, props))
  return { bundle, log, render }
}

function checkInbox(code) {
  const { bundle, log, render } = execute(code)
  const loaded = ['format:minutes', 'legacy:ready', 'panel:summary', 'panel:tickets', 'entry:2']
  assert.deepEqual(log, loaded, 'inbox module effects')

  const props = { user: { name: 'Ada', theme: 'dark' } }
  const badge = (tone, text) => `<span class="badge badge-${tone}" data-theme="dark">${text}</span>`
  const row = (id, title, tone, time) => `<li id="ticket-${id}"><b>${title}</b> ${badge(tone, time)}</li>`
  const page = (rows, open, left) => `<main class="stack gap-2"><h1>Inbox for Ada</h1>` +
    `<section class="card"><h2>Tickets</h2><ul>${rows.join('')}</ul></section>` +
    `<section class="card"><h2>Summary</h2>${badge('neutral', `${open} open`)}<p>${left} left</p>` +
    `<footer><span>ada: ${open}</span></footer></section></main>`
  const fan = row(3, 'Slow &amp; noisy fan', 'open', '1h 30m')
  assert.equal(render(props), page([row(1, 'Printer on fire', 'open', '30m'), fan], 2, '2h 0m'), 'inbox first render')

  assert.equal(bundle.run('close', 1), 1)
  bundle.run('filter', 'all')
  assert.deepEqual(log, [...loaded, 'open:1', 'open:1'], 'inbox store listener')
  assert.equal(render(props), page([
    row(1, 'Printer on fire', 'closed', '30m'), row(2, 'Reset &quot;admin&quot; password', 'closed', '5m'), fan,
  ], 1, '1h 30m'), 'inbox render after commands')
}

function checkShop(code) {
  const { bundle, log, render } = execute(code)
  const loaded = ['format:money', 'locale:en', 'locale:fr', 'rule:discount', 'legacy:ready', 'entry']
  assert.deepEqual(log, loaded, 'shop module effects')

  const row = (sku, name, price, path, points, buy) => `<tr>` +
    `<td><svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="${path}"></path></svg>${name}</td>` +
    `<td>${price}</td><td><svg class="sparkline"><polyline points="${points}"></polyline></svg></td><td>${sku}</td>` +
    `<td><button type="button" class="button button-primary">${buy} ${name}</button></td></tr>`
  const page = (title, buy, body, count) => `<div class="stack gap-3"><h1>${title}</h1><table><thead><tr>` +
    `<th>Product</th><th>Price</th><th>Trend</th><th>Code</th><th>Buy</th></tr></thead><tbody>` +
    row('tea', 'Tea', '$4.50', 'M0 0h2v2z', '0,7.5 10,0 20,5', buy) +
    row('mug', 'Mug', '$12.00', 'M1 7h3v3z', '0,5 10,5 20,0', buy) +
    `</tbody></table><section class="card"><h2>Cart</h2>${body}` +
    `<footer><span class="badge badge-info" data-theme="light">${count}</span></footer></section></div>`
  assert.equal(render(), page('2 products', 'Add', '<p>Your cart is empty</p>', 0), 'shop first render')
  assert.equal(bundle.discounts(), 0)

  for (const sku of ['tea', 'tea', 'mug']) bundle.press(sku)
  bundle.setLocale('fr')
  assert.deepEqual(log, [...loaded, '{"tea":1}', '{"tea":2}', '{"tea":2,"mug":1}'], 'shop cart listener')
  assert.equal(render(), page('2 produits', 'Ajouter', '<strong>Montant: $18.90</strong>', 3), 'shop render after clicks')
  assert.equal(bundle.discounts(), 1, 'shop discount closure')
}

// An independent pricing example exercises locals and folding without changing the two
// existing inputs. Keep the annual price in cents and only round when displaying it.
const pricing = {
  'pricing.jsx': `
import { memo } from 'react';
const TrialBanner = /* @__PURE__ */ memo(function TrialBanner() {
  return <p>Your free trial ends in a week.</p>;
});
const monthly = seats => seats * 1250;
export function App({ seats, annual }) {
  const plans = ['starter', 'team', 'enterprise'];
  const trialPeriod = 14 * 24 * 60 * 60;
  function renewalNotice() { return plans.join(' / ') + ': ' + trialPeriod; }
  const cents = monthly(seats);
  const yearly = 12 - 2;
  const price = annual ? cents * yearly : cents;
  const debug = false && log.push('pricing', seats, price);
  const label = annual ? 'year' : 'month';
  return <output>{seats} seats: \${(price / 100).toFixed(2)} per {label}</output>;
}`,
  react: library.react,
  'react/jsx-runtime': library['react/jsx-runtime'],
}

function checkPricing(code) {
  const { render, log } = execute(code)
  assert.equal(render({ seats: 3, annual: false }), '<output>3 seats: $37.50 per month</output>')
  assert.equal(render({ seats: 5, annual: true }), '<output>5 seats: $625.00 per year</output>')
  assert.deepEqual(log, [])
}

export async function workloads() {
  return [
    { name: 'React inbox', files: list({ ...inbox, ...library }), check: checkInbox },
    { name: 'React shop', files: list({ ...shop, ...library }), check: checkShop },
    { name: 'React pricing', files: list(pricing), check: checkPricing },
  ]
}
