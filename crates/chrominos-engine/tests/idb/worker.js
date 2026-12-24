// A worker shares its page's databases (same origin).
const r = indexedDB.open('w1', 1);
r.onupgradeneeded = () => r.result.createObjectStore('s');
r.onsuccess = () => {
  const db = r.result;
  const t = db.transaction('s', 'readwrite');
  t.objectStore('s').put({ from: 'worker', at: new Date(7) }, 'k');
  t.oncomplete = () => { db.close(); postMessage(['done', typeof IDBKeyRange, typeof IDBCursorWithValue, String(self.indexedDB)].join(',')); };
};
r.onerror = () => postMessage('error ' + r.error.name);
