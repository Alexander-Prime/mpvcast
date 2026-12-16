// Runs yt-dlp's challenge solver scripts in one long-lived process, so V8
// reuses its compilation of YouTube's player from one video to the next.
//
// Each connection sends one script and closes its sending side. The reply is
// a JSON object with what the script logged as `stdout`, or with `error` if it
// threw.

const [socketPath] = Deno.args;

const run = (script) => {
  const lines = [];
  const console = { log: (...values) => lines.push(`${values.join(" ")}\n`) };
  try {
    new Function("console", script)(console);
    return { stdout: lines.join("") };
  } catch (error) {
    return { error: error instanceof Error ? error.stack : String(error) };
  }
};

const readAll = async (connection) => {
  const chunks = [];
  while (true) {
    const buffer = new Uint8Array(1 << 16);
    const size = await connection.read(buffer);
    if (size === null) {
      return new TextDecoder().decode(await new Blob(chunks).arrayBuffer());
    }
    chunks.push(buffer.subarray(0, size));
  }
};

const writeAll = async (connection, bytes) => {
  for (let written = 0; written < bytes.length; ) {
    written += await connection.write(bytes.subarray(written));
  }
};

const respond = async (connection) => {
  try {
    const script = await readAll(connection);
    await writeAll(connection, new TextEncoder().encode(JSON.stringify(run(script))));
  } catch {
    // The run stopped and its client hung up before the reply.
  } finally {
    connection.close();
  }
};

for await (const connection of Deno.listen({ transport: "unix", path: socketPath })) {
  respond(connection);
}
