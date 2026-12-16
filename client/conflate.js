/**
 * Wraps an async function so only one call runs at a time. Calls made while
 * one is running are conflated into a single pending call with the latest
 * arguments, which runs once the running call settles.
 */
export const conflate = (fn) => {
  const state = { running: false, pending: null };

  const run = async (args) => {
    state.running = true;
    try {
      await fn(...args);
    } finally {
      state.running = false;
      const pending = state.pending;
      state.pending = null;
      if (pending) run(pending);
    }
  };

  return (...args) => {
    if (state.running) state.pending = args;
    else run(args);
  };
};
