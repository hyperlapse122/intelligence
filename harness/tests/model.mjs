// A model whose answers the test controls, for both hosts.
import { setTimeout as delay } from 'node:timers/promises';

/** Every goal of a run that this model answers starts with this. */
export const HELD = 'held ';

export async function until(done, what, seconds = 20) {
  const deadline = Date.now() + seconds * 1000;
  for (;;) {
    const value = await done();
    if (value) return value;
    if (Date.now() > deadline) throw new Error('Timed out waiting for ' + what);
    await delay(50);
  }
}

export function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}

export function heldModel() {
  const calls = new Map();
  const of = goal => {
    if (!calls.has(goal)) calls.set(goal, { count: 0, ...deferred() });
    return calls.get(goal);
  };
  return {
    count: goal => of(goal).count,
    arrived: goal => until(() => of(goal).count > 0, 'the model call of ' + goal),
    /** Answers the waiting call and all later ones. */
    answer: (goal, content) => of(goal).resolve(content),
    /** Breaks the connection of the waiting call. The next one waits again. */
    lose(goal) {
      const call = of(goal);
      calls.set(goal, { count: call.count, ...deferred() });
      call.resolve(null);
    },
    /** Takes a parsed chat request. */
    async handle({ model, messages, stream }, response) {
      const call = of(messages[1].content);
      call.count++;
      const content = await call.promise;
      if (content === null) return response.destroy();
      if (!stream) {
        return response.end(JSON.stringify({ model, choices: [{ message: { role: 'assistant', content } }] }));
      }
      const event = { choices: [{ delta: { content }, finish_reason: 'stop' }] };
      response.end('data: ' + JSON.stringify(event) + '\n\ndata: [DONE]\n\n');
    },
  };
}
