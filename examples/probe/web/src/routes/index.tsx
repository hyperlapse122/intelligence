import { createFileRoute } from '@tanstack/react-router';
import { createServerFn } from '@tanstack/react-start';
import { getRequest } from '@tanstack/react-start/server';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { forward } from '../forward';
import { message } from '../messages';

type Note = { text: string; version: number; summary: string | null };
type Result = { note: Note } | { error: string };

async function read(answer: Response): Promise<Result> {
  if (answer.ok) return { note: await answer.json() };
  const body = (await answer.json().catch(() => ({}))) as { error?: string };
  return { error: body.error ?? 'unavailable' };
}

const load = createServerFn().handler(async (): Promise<Result> => {
  const { headers } = getRequest();
  return forward(new Request('https://web/v1/note', { headers }), '/v1/note').then(read, () => ({ error: 'unavailable' }));
});

export const Route = createFileRoute('/')({
  validateSearch: ({ error }: Record<string, unknown>): { error?: string } =>
    typeof error === 'string' ? { error } : {},
  // Awaited, so the first HTML holds the note.
  loader: () => load(),
  component: Page,
});

function Page() {
  const result = Route.useLoaderData();
  const { error } = Route.useSearch();
  if ('note' in result) return <PrivateNote first={result.note} />;
  const code = result.error === 'sign-in' ? error : result.error;
  return (
    <main>
      <header>
        <p>Intelligence Probe</p>
        <h1>비공개 메모</h1>
      </header>
      {code && <p className="problem">{message(code)}</p>}
      <p>로그인하면 내 메모를 볼 수 있어요.</p>
      <form method="post" action="/v1/sign-in">
        <button>로그인</button>
      </form>
    </main>
  );
}

function PrivateNote({ first }: { first: Note }) {
  const [note, setNote] = useState(first);
  const [changed, setChanged] = useState(false);
  const [working, setWorking] = useState('');
  const [done, setDone] = useState('');
  const [problem, setProblem] = useState('');
  // Without the script a press would do nothing, so the buttons wait for it.
  const [ready, setReady] = useState(false);
  useEffect(() => setReady(true), []);
  const field = useRef<HTMLTextAreaElement>(null);
  // The same content keeps its id, so that a second try after a lost answer takes effect once.
  const request = useRef({ content: '', id: '' });

  async function send(method: string, path: string, content: object): Promise<Result> {
    const key = path + JSON.stringify(content);
    if (request.current.content !== key) request.current = { content: key, id: crypto.randomUUID() };
    const body = JSON.stringify({ request: request.current.id, ...content });
    const result = await fetch(path, { method, body, headers: { 'Content-Type': 'application/json' } })
      .then(read)
      .catch(() => ({ error: 'unavailable' }));
    if ('error' in result && result.error === 'no-summary') request.current = { content: '', id: '' };
    return result;
  }
  async function run(name: string, success: string, work: () => Promise<Result>) {
    setWorking(name);
    setDone('');
    setProblem('');
    const result = await work();
    setWorking('');
    if ('error' in result) return setProblem(result.error);
    setNote(result.note);
    setChanged(field.current?.value !== result.note.text);
    setDone(success);
  }
  function save(event: FormEvent) {
    event.preventDefault();
    const text = field.current?.value ?? '';
    return run('저장하고 있어요.', '메모를 저장했어요.', async () => {
      const result = await send('PUT', '/v1/note', { text, version: note.version });
      return 'error' in result && result.error === 'unavailable' ? { error: 'unconfirmed' } : result;
    });
  }
  function summarize() {
    return run('메모를 요약하고 있어요.', '요약을 저장했어요.', () =>
      send('POST', '/v1/summary', { version: note.version }),
    );
  }

  const waiting = !ready || working !== '';
  return (
    <main>
      <header>
        <p>Intelligence Probe · 개인 작업 공간</p>
        <h1>비공개 메모</h1>
      </header>
      <form onSubmit={save}>
        <label htmlFor="text">메모</label>
        <textarea
          id="text"
          ref={field}
          rows={8}
          defaultValue={first.text}
          aria-describedby={changed ? 'hint' : undefined}
          onInput={event => setChanged(event.currentTarget.value !== note.text)}
        />
        <div className="actions">
          <button disabled={waiting}>저장</button>
          <button type="button" className="quiet" disabled={waiting || changed || note.version === 0} onClick={summarize}>
            요약
          </button>
        </div>
        {changed && <p id="hint" className="hint">저장하지 않은 내용이 있어요. 저장하면 요약할 수 있어요.</p>}
        <p role="status">{working || done}</p>
        <p role="alert" className="problem">{problem && message(problem)}</p>
      </form>
      {note.summary !== null && (
        <section>
          <h2>요약</h2>
          <p>{note.summary}</p>
          <p className="hint">AI가 저장된 메모를 요약했어요. 원문과 다를 수 있으니 확인하세요.</p>
        </section>
      )}
    </main>
  );
}
