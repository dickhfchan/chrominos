// Dexie (tests/dexie/dexie.js, 4.4.7, Apache-2.0: LICENSE.dexie) through
// its everyday API, the same in a window, a classic worker and a module
// worker. Each step's result or error goes into one line.
globalThis.dexieSuite = async function (Dexie, tag) {
  const show = (v) => {
    if (v === undefined) return 'undef';
    if (v === null) return 'null';
    if (Array.isArray(v)) return '[' + v.map(show).join(',') + ']';
    if (typeof v === 'object') return '{' + Object.keys(v).map((k) => k + '=' + show(v[k])).join(',') + '}';
    return String(v);
  };
  const out = [];
  const step = async (name, f) => {
    try {
      out.push(name + '=' + show(await f()));
    } catch (e) {
      out.push(name + '!' + (e && e.name) + ':' + (e && e.message));
    }
  };
  const names = (rows) => rows.map((r) => r.name);
  const dbName = 'dx-' + tag;
  const db = new Dexie(dbName);
  db.version(1).stores({ friends: '++id, name, age, *tags, [name+age]', kv: '&k' });
  await step('open', async () => { await db.open(); return db.verno + '/' + db.tables.map((t) => t.name).join(','); });
  await step('bulkAdd', () => db.friends.bulkAdd([{ name: 'ann', age: 31, tags: ['a', 'b'] }, { name: 'bob', age: 25, tags: ['b'] }, { name: 'cy', age: 40, tags: [] }]));
  await step('put', () => db.kv.put({ k: 'x', v: 1 }));
  await step('get', () => db.friends.get(1));
  await step('getBy', () => db.friends.get({ name: 'bob' }));
  await step('above', async () => names(await db.friends.where('age').above(30).toArray()));
  await step('anyOf', () => db.friends.where('name').anyOf('cy', 'ann').primaryKeys());
  await step('multi', async () => names(await db.friends.where('tags').equals('b').toArray()));
  await step('compound', async () => names(await db.friends.where('[name+age]').between(['ann', 0], ['bob', 99]).toArray()));
  await step('orderBy', () => db.friends.orderBy('name').reverse().keys());
  await step('filter', () => db.friends.filter((f) => f.age < 35).count());
  await step('modify', () => db.friends.where('age').below(30).modify({ age: 26 }));
  await step('sortBy', async () => names(await db.friends.where('age').between(20, 45).sortBy('name')));
  await step('tx', () => db.transaction('rw', db.friends, db.kv, async () => {
    await db.friends.add({ name: 'dee', age: 22, tags: [] });
    // Native promises awaited inside the transaction keep it alive
    // (Dexie's zones follow them).
    await Promise.resolve();
    await new Promise((r) => r());
    const n = await db.friends.count();
    await db.kv.put({ k: 'n', v: n });
    return n + ':' + (Dexie.currentTransaction && Dexie.currentTransaction.mode);
  }));
  await step('afterTx', () => db.kv.get('n'));
  await step('rollback', async () => {
    let why = '';
    try {
      await db.transaction('rw', db.friends, async () => {
        await db.friends.add({ name: 'eve', age: 1, tags: [] });
        throw new Error('nope');
      });
    } catch (e) {
      why = e.message;
    }
    return (await db.friends.count()) + ':' + why;
  });
  await step('nested', () => db.transaction('rw', db.friends, async () => {
    const inner = await db.transaction('r', db.friends, () => db.friends.count());
    return inner + ':' + (await db.friends.where('name').startsWith('d').count());
  }));
  await step('liveQuery', () => new Promise((resolve, reject) => {
    const seen = [];
    let sub = null;
    const timer = setTimeout(() => resolve('timeout ' + seen.join(',')), 5000);
    sub = Dexie.liveQuery(() => db.friends.count()).subscribe({
      next: (v) => {
        seen.push(v);
        if (seen.length === 1) db.friends.add({ name: 'fay', age: 50, tags: [] });
        if (seen.length === 2) { clearTimeout(timer); sub.unsubscribe(); resolve(seen.join(',')); }
      },
      error: reject,
    });
  }));
  await step('delete', () => db.friends.where('name').equals('bob').delete());
  await step('bulkGet', async () => (await db.friends.bulkGet([1, 2, 99])).map((r) => r && r.name));
  await step('toCollection', async () => names(await db.friends.toCollection().limit(2).toArray()));
  await step('each', async () => { const seen = []; await db.friends.orderBy('age').each((f) => seen.push(f.age)); return seen; });
  await step('dexiePromise', () => Dexie.Promise.all([Dexie.Promise.resolve(1), Promise.resolve(2)]).then((v) => v.join('+')));
  await step('names', () => Dexie.getDatabaseNames().then((n) => n.includes(dbName)));
  db.close();
  await step('deleteDb', () => Dexie.delete(dbName));
  await step('exists', () => Dexie.exists(dbName));
  return out.join(' ');
};
