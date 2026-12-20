// STQueue supplies a job-scoped model adapter and answers each authorised read.
// No coding-agent loader, provider fallback, session store, plugins or shell.
import { Agent } from "@earendil-works/pi-agent-core";
import { createAssistantMessageEventStream } from "@earendil-works/pi-ai";
import { obj } from "@earendil-works/pi-schema";
import { createInterface } from "node:readline";

const denied = ["net", "fs.read", "fs.write", "child", "worker", "addons", "ffi", "inspector"];
if (!process.permission || denied.some(scope => process.permission.has(scope))) {
  throw Error("Expected a restricted Pi runtime");
}

const input = createInterface({ input: process.stdin, terminal: false });
const lines = input[Symbol.asyncIterator]();
const read = async () => JSON.parse((await lines.next()).value);
const emit = event => process.stdout.write(JSON.stringify(event) + "\n");
async function request(event) {
  emit(event);
  return read();
}

try {
  const { approved } = await read();
  const tools = approved.map(name => ({
    name, label: name, description: "Read " + name + " for this CI failure.",
    parameters: obj({}),
    async execute() {
      const facts = await request({ read: name });
      return { content: [{ type: "text", text: JSON.stringify(facts) }], details: {} };
    }
  }));
  const model = { id: "stqueue-9b", name: "Local 9B", api: "stqueue", provider: "local",
    baseUrl: "", reasoning: false, input: ["text"], contextWindow: 4096, maxTokens: 140,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } };
  let turn = 0;
  const streamFn = async (_model, context) => {
    if (++turn > 2) throw Error("Unexpected turn");
    const planning = turn === 1;
    const results = context.messages.filter(m => m.role === "toolResult");
    if (results.some(r => r.isError)) throw Error("Read rejected");
    const content = planning
      ? (await request("plan")).map((name,i) => ({ type: "toolCall", id: "read-" + i, name, arguments: {} }))
      : [{ type: "text", text: JSON.stringify(await request({ explain: results.map(m => m.toolName) })) }];
    const reason = planning ? "toolUse" : "stop";
    const message = { role: "assistant", api: model.api, provider: model.provider, model: model.id,
      content, timestamp: Date.now(), stopReason: reason,
      usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { ...model.cost, total: 0 } } };
    const events = createAssistantMessageEventStream();
    events.push({ type: "done", reason, message });
    events.end(message);
    return events;
  };
  const agent = new Agent({ initialState: { model, tools }, streamFn, toolExecution: "sequential" });
  await agent.prompt("Inspect this failure with approved summary reads and explain it locally.");
  if (turn !== 2 || agent.state.messages.at(-1)?.stopReason !== "stop") throw Error("Incomplete review");
  emit("done");
} finally {
  input.close();
  process.stdin.unref();
}
