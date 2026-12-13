// Shared by the panel and the overlay: the token from the URL (#token=...),
// the live event stream and the control API.

const params = new URLSearchParams(location.hash.slice(1));
export const token = params.get('token') ?? '';
export const options = params;

export function connect(handlers) {
  let source;
  const open = () => {
    source = new EventSource(`/events?token=${encodeURIComponent(token)}`);
    for (const [event, handler] of Object.entries(handlers)) {
      source.addEventListener(event, (e) => handler(JSON.parse(e.data)));
    }
    source.onerror = () => {
      handlers.offline?.();
      source.close();
      setTimeout(open, 2000);
    };
  };
  open();
}

export async function post(action, body) {
  const response = await fetch(`/api/${action}`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', 'x-token': token },
    body: body ? JSON.stringify(body) : undefined,
  });
  const result = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(result.error ?? `HTTP ${response.status}`);
  return result;
}

export function escapeHtml(text) {
  return String(text ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}
