/** Server-side only. The host resolves a verified channel sender to a private credential. */
export type Command =
  | {kind:"enqueue";id:string;messageId:string;content:string}
  | { kind: "start"; id: string; goal: string; route?: string }
  | { kind: "read" | "drive"; id: string }
  | { kind: "step" | "cancel" | "approve" | "reject" | "retry" | "compact"; id: string; version: number }
  | { kind: "receipt" | "steer"; id: string; version: number; output: string };

export interface Result {
  status: number;
  value?: { version: number; run: { status: unknown; inbox_cursor: number } } | {position:number} | null;
}

export interface AgentBinding {
  stream(authorization:string,id:string,version:number):Promise<ReadableStream<Uint8Array>>;
  execute(authorization: string, command: Command): Promise<Result>;
}

export function spaceClient(binding: AgentBinding, authorization: string) {
  async function send(command: Command) {
    const result = await binding.execute(authorization, command);
    if (result.status < 200 || result.status >= 300) {
      throw new Error(`Agent operation failed (${result.status})`);
    }
    return result.value && "position" in result.value ? null : result.value;
  }
  return {
    stream: (id:string,version:number) => binding.stream(authorization,id,version),
    enqueue: async (id:string,messageId:string,content:string) => {
      const result=await binding.execute(authorization,{kind:"enqueue",id,messageId,content});
      if(result.status!==202 || !result.value || !("position" in result.value)) throw new Error("Queue request failed ("+result.status+")");
      return result.value.position;
    },
    step: (id:string,version:number) => send({kind:"step",id,version}),
    start: (id: string, goal: string, route?: string) => send({kind:"start",id,goal,route}),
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
