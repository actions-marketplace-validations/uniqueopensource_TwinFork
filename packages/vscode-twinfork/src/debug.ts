import * as vscode from "vscode";
import { Trace, Result, label, move, source } from "./model";

export class Adapter implements vscode.DebugAdapter {
  private emitter = new vscode.EventEmitter<vscode.DebugProtocolMessage>();
  readonly onDidSendMessage = this.emitter.event;
  private seq = 1;
  private events: Trace[] = [];
  private cursor = 0;
  constructor(
    private root: string,
    private load: (file: string) => Promise<Result>,
    private valid: (file: string) => boolean,
    private base: vscode.Uri,
  ) {}
  dispose() {
    this.emitter.dispose();
  }
  private emit(message: Record<string, unknown>) {
    this.emitter.fire({
      seq: this.seq++,
      ...message,
    } as vscode.DebugProtocolMessage);
  }
  async handleMessage(m: vscode.DebugProtocolMessage) {
    const req = m as {
      seq: number;
      command: string;
      arguments?: Record<string, unknown>;
    };
    const c = req.command;
    const a = req.arguments ?? {};
    const respond = (body: unknown = {}, success = true, message?: string) =>
      this.emit({
        type: "response",
        request_seq: req.seq,
        command: c,
        success,
        body,
        message,
      });
    const event = (event: string, body: unknown = {}) =>
      this.emit({ type: "event", event, body });
    const stop = () =>
      event("stopped", {
        reason: "step",
        threadId: 1,
        allThreadsStopped: true,
      });
    try {
      const current = this.events[this.cursor];
      switch (c) {
        case "initialize":
          respond({
            supportsStepBack: true,
            supportsConfigurationDoneRequest: true,
            supportsRestartRequest: true,
          });
          event("initialized");
          break;
        case "launch": {
          const report = await this.load(String(a.bundle));
          if (!report.matched || !report.events?.length)
            throw Error("No matching replay events");
          this.events = report.events;
          this.cursor = 0;
          respond();
          stop();
          break;
        }
        case "threads":
          respond({ threads: [{ id: 1, name: "Deterministic trace" }] });
          break;
        case "stackTrace": {
          const frames = [];
          let x: Trace | undefined = current;
          const seen = new Set<number>();
          while (x && !seen.has(x.index) && frames.length < 64) {
            seen.add(x.index);
            const file = source(this.root, x.input.file);
            let safe: string | undefined;
            try {
              if (file && this.valid(file)) safe = file;
            } catch {}
            frames.push({
              id: x.index + 1,
              name: label(x).slice(0, 100),
              source: safe
                ? this.base.scheme === "file"
                  ? { path: safe }
                  : {
                      name: safe.split("/").pop(),
                      path: this.base.with({ path: safe }).toString(),
                    }
                : undefined,
              line: Math.max(1, x.input.line),
              column: 1,
            });
            x =
              x.input.parent == null ? undefined : this.events[x.input.parent];
          }
          respond({ stackFrames: frames, totalFrames: frames.length });
          break;
        }
        case "source": {
          const src = source(
            this.root,
            this.events[Number(a.sourceReference) - 1]?.input.file,
          );
          if (!src || !this.valid(src)) throw Error("Unknown source");
          const file = await vscode.workspace.openTextDocument(
            this.base.with({ path: src }),
          );
          respond({ content: file.getText() });
          break;
        }
        case "scopes":
          respond({
            scopes: [
              {
                name: "Event, rows and payload",
                variablesReference: Number(a.frameId) || this.cursor + 1,
                expensive: false,
              },
            ],
          });
          break;
        case "variables": {
          const item = this.events[Number(a.variablesReference) - 1];
          const variables = Object.entries(item ?? {}).map(([name, value]) => ({
            name,
            value: JSON.stringify(value),
            variablesReference: 0,
          }));
          respond({ variables });
          break;
        }
        case "next":
        case "stepIn":
        case "stepOut":
        case "stepBack":
        case "continue":
        case "reverseContinue":
          this.cursor = move(this.cursor, this.events.length, c, this.events);
          respond({ allThreadsContinued: true });
          stop();
          break;
        case "restart":
          this.cursor = 0;
          respond();
          stop();
          break;
        case "terminate":
        case "disconnect":
          respond();
          event("terminated");
          break;
        case "configurationDone":
          respond();
          break;
        case "setBreakpoints":
          respond({ breakpoints: [] });
          break;
        default:
          respond({}, false, "Unsupported trace request");
          break;
      }
    } catch (error) {
      respond({}, false, String(error));
    }
  }
}
