// Web build of '@tauri-apps/api/event': one WebSocket to tarn-server carries
// every backend event ("player", "auth", "toast", ...).
type Handler = (e: { event: string; payload: any; id: number }) => void;

const handlers = new Map<string, Set<Handler>>();
let ws: WebSocket | null = null;
let retry = 500;

function connect() {
  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  ws = new WebSocket(`${proto}://${location.host}/api/events`);
  ws.onopen = () => {
    retry = 500;
  };
  ws.onmessage = (m) => {
    try {
      const { event, payload } = JSON.parse(m.data);
      for (const h of handlers.get(event) ?? []) {
        try {
          h({ event, payload, id: 0 });
        } catch (err) {
          console.error(err);
        }
      }
    } catch {
      /* not ours */
    }
  };
  ws.onclose = () => {
    ws = null;
    setTimeout(connect, retry);
    retry = Math.min(retry * 2, 8000);
  };
}

export type UnlistenFn = () => void;

export async function listen<T = any>(
  event: string,
  handler: (e: { event: string; payload: T; id: number }) => void,
): Promise<UnlistenFn> {
  if (!ws) connect();
  let set = handlers.get(event);
  if (!set) handlers.set(event, (set = new Set()));
  set.add(handler as Handler);
  return () => set!.delete(handler as Handler);
}

export async function once<T = any>(event: string, handler: (e: { event: string; payload: T; id: number }) => void) {
  const un = await listen<T>(event, (e) => {
    un();
    handler(e);
  });
  return un;
}

export async function emit() {}
