import { useEffect, useState } from "preact/hooks";

// The server pings every 15 seconds while nothing changes.
const SILENCE_LIMIT_MS = 30_000;
const RETRY_DELAY_MS = 2_000;

/**
 * Calls `onState` with each state the server sends, reconnecting whenever
 * the stream fails or falls silent. Returns a function that stops it.
 */
const followServer = (onState) => {
  const connection = { stream: null, lastHeard: 0, retry: null };
  const heard = () => (connection.lastHeard = Date.now());

  const connect = () => {
    connection.stream?.close();
    clearTimeout(connection.retry);
    const stream = new EventSource("/events");
    connection.stream = stream;
    heard();
    stream.onmessage = (event) => {
      heard();
      onState(JSON.parse(event.data));
    };
    stream.addEventListener("ping", heard);
    stream.onerror = () => {
      if (stream === connection.stream && stream.readyState === EventSource.CLOSED) {
        connection.retry = setTimeout(connect, RETRY_DELAY_MS);
      }
    };
  };

  const reconnectIfSilent = () => {
    if (Date.now() - connection.lastHeard > SILENCE_LIMIT_MS) connect();
  };

  const onVisibilityChange = () => {
    if (!document.hidden) reconnectIfSilent();
  };

  const watchdog = setInterval(reconnectIfSilent, RETRY_DELAY_MS);
  document.addEventListener("visibilitychange", onVisibilityChange);
  connect();

  return () => {
    clearInterval(watchdog);
    clearTimeout(connection.retry);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    connection.stream.close();
  };
};

/** The latest status and queue from the server, or null until the first arrives. */
export const useServerState = () => {
  const [state, setState] = useState(null);
  useEffect(() => followServer(setState), []);
  return state;
};
