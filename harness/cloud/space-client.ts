/** Server-side only. The caller resolves a verified channel sender to a space of its app. */
export type Command =
  | {kind:"enqueue";id:string;messageId:string;content:string}
  | { kind: "start"; id: string; goal: string; route?: string; background?: boolean }
  | { kind: "read" | "drive"; id: string }
  | { kind: "step" | "cancel" | "approve" | "reject" | "retry" | "compact" | "delete"; id: string; version: number }
  | { kind: "receipt" | "steer"; id: string; version: number; output: string };

export interface Result {
  status: number;
  value?: { version: number; run: { status: unknown; inbox_cursor: number } } | {position:number} | null;
}

/** The parts of a request that an app token covers. */
export interface Call {
  method: string;
  path: string;
  version?: number;
  body?: string;
}

export interface AgentBinding {
  stream(authorization:string,id:string,version:number,seal?:string):Promise<ReadableStream<Uint8Array>>;
  execute(authorization: string, command: Command, seal?: string): Promise<Result>;
}

/**
 * The request of a command, or null when it is invalid. The caller signs this request and the
 * harness builds it again from the command, so both use this function.
 */
export function commandCall(command: Command): Call | null {
  const {id, kind} = command;
  if (typeof id !== "string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(id)) return null;
  const path = "/runs/"+id;
  const method = "POST";
  switch (kind) {
    case "read": return {method:"GET",path};
    case "drive": return {method,path:path+"/drive"};
    case "start":
      return {method,path,body:JSON.stringify({goal:command.goal,
        route:command.route ?? "default",background:command.background})};
    case "enqueue":
      return {method,path:path+"/enqueue",
        body:JSON.stringify({message_id:command.messageId,content:command.content})};
    case "step": case "cancel": case "approve": case "reject": case "retry": case "compact":
    case "receipt": case "steer": case "delete": {
      const {version} = command;
      if (!Number.isSafeInteger(version) || version < 0 || version > 0xffffffff) return null;
      if (kind === "delete") return {method:"DELETE",path,version};
      const call = {method,path:path+"/"+kind,version};
      if (kind !== "receipt" && kind !== "steer") return call;
      return typeof command.output === "string" ? {...call,body:command.output} : null;
    }
    default: return null;
  }
}

/**
 * `sign` returns the Authorization header for one request. Every call asks for a new one. `seal`
 * returns the key of a run, always the same one, or undefined for a background run.
 */
export function spaceClient(
  binding: AgentBinding,
  sign: (call: Call) => Promise<string>,
  seal: (id: string) => Promise<string | undefined>,
) {
  async function execute(command: Command) {
    const call = commandCall(command);
    if (!call) throw new TypeError("Invalid agent command");
    return binding.execute(await sign(call), command, await seal(command.id));
  }
  async function send(command: Command) {
    const result = await execute(command);
    if (result.status < 200 || result.status >= 300) {
      throw new Error(`Agent operation failed (${result.status})`);
    }
    return result.value && "position" in result.value ? null : result.value;
  }
  return {
    stream: async (id:string,version:number) => {
      const call = commandCall({kind:"step",id,version});
      if (!call) throw new TypeError("Invalid stream request");
      return binding.stream(await sign(call),id,version,await seal(id));
    },
    enqueue: async (id:string,messageId:string,content:string) => {
      const result=await execute({kind:"enqueue",id,messageId,content});
      if(result.status!==202 || !result.value || !("position" in result.value)) throw new Error("Queue request failed ("+result.status+")");
      return result.value.position;
    },
    step: (id:string,version:number) => send({kind:"step",id,version}),
    start: (id: string, goal: string, route?: string, background?: boolean) =>
      send({kind:"start",id,goal,route,background}),
    delete: async (id: string, version: number) => {
      const {status} = await execute({kind:"delete",id,version});
      if (status !== 204 && status !== 404) throw new Error(`Agent operation failed (${status})`);
    },
    read: (id: string) => send({kind:"read",id}),
    drive: (id: string) => send({kind:"drive",id}),
    approve: (id: string, version: number) => send({kind:"approve",id,version}),
    reject: (id: string, version: number) => send({kind:"reject",id,version}),
    retry: (id: string, version: number) => send({kind:"retry",id,version}),
    compact: (id: string, version: number) => send({kind:"compact",id,version}),
    steer: (id: string, version: number, instruction: string) => send({kind:"steer",id,version,output:instruction}),
    receipt: (id: string, version: number, output: string) => send({kind:"receipt",id,version,output}),
    cancel: (id: string, version: number) => send({kind:"cancel",id,version}),
  };
}
