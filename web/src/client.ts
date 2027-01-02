/** Talks to the server. */

import {
  type ClientMessage,
  type Command,
  type ErrorInfo,
  INSTANCE_HEADER,
  type ItemInfo,
  type NewItem,
  PROTOCOL_VERSION,
  type Position,
  type ProjectEntry,
  type ProjectInfo,
  REVISION_HEADER,
  type ServerMessage,
  type SessionInfo,
  type SymbolInfo,
  decodeUpdate,
} from "./protocol.ts";
import { type Scene, SceneError, changeScene, decodeScene } from "./scene.ts";

/** How long to wait before connecting again, in milliseconds. It doubles each time. */
const FIRST_DELAY = 500;
const LONGEST_DELAY = 10_000;

/** After how many scenes in a row that cannot be followed to stop, and tell the user. */
const MAX_USELESS = 3;

/**
 * How often to send something, in milliseconds. If the network goes away without a word, the
 * browser only finds out once what it sends does not arrive.
 */
const SIGN_OF_LIFE = 30_000;

/**
 * What to say if the server has no project with the ID that the page has, and gives projects
 * another ID when it is started again.
 */
export const UNKNOWN_PROJECT =
  "The server has no such project. If the server was started again, open the project from the " +
  "list of projects.";

/** What to say if it has none, and its IDs last. */
export const GONE_PROJECT = "The server has no such project. It may have been deleted.";

/**
 * Why a command is dropped that had no answer when somebody else signed in. Whether the server
 * carried it out before that is not known.
 */
export const OTHER_USER =
  "somebody else is signed in now, and the server is not asked for this in their name";

/** How many drawings to keep, so that they are shown at once when the user goes back. */
const KEPT_DRAWINGS = 8;

/** The server refused, and said why. */
export class ServerError extends Error {
  override name = "ServerError";
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

/** The parts of the browser that this needs, which tests replace. */
export interface Network {
  /** With `GET`, unless `method` says otherwise. */
  fetch(path: string, method?: string): Promise<Response>;
  connect(path: string): WebSocket;
}

const BROWSER: Network = {
  fetch: (path, method = "GET") => fetch(path, { method }),
  connect(path) {
    const url = new URL(path, location.href);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    return new WebSocket(url);
  },
};

async function request(
  network: Network,
  path: string,
  parameters: Record<string, string> = {},
  method?: string,
) {
  const query = new URLSearchParams(parameters).toString();
  const response = await network.fetch(query ? `${path}?${query}` : path, method);
  if (response.ok) return response;
  const info = (await response.json().catch(() => null)) as ErrorInfo | null;
  throw new ServerError(response.status, info?.error ?? `The server answered ${response.status}.`);
}

/** Fails if the server is of another version. */
async function fetchSession(network: Network): Promise<SessionInfo> {
  const session = (await (await request(network, "/api/session")).json()) as SessionInfo;
  if (session.protocolVersion !== PROTOCOL_VERSION) {
    throw new Error("The server is of another version than this page. Load the page again.");
  }
  return session;
}

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

/** Which revision a scene is of. Fails if the server, or something on the way, left that out. */
function positionOf({ headers }: Response): Position {
  const instance = headers.get(INSTANCE_HEADER);
  const revision = headers.get(REVISION_HEADER);
  const number = revision && /^\d+$/.test(revision) ? Number(revision) : NaN;
  // Without this, changes could not be told from those that the scene already has.
  if (!instance || !UUID.test(instance) || !Number.isSafeInteger(number)) {
    throw new Error(
      "The drawing could not be loaded: the server did not say which revision it is.",
    );
  }
  return { instance, revision: number };
}

/** A random UUID. Browsers only have a function for that on pages with HTTPS. */
export function randomId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6]! & 0x0f) | 0x40;
  bytes[8] = (bytes[8]! & 0x3f) | 0x80;
  const hex = [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  return hex.replace(/(.{8})(.{4})(.{4})(.{4})(.{12})/, "$1-$2-$3-$4-$5");
}

/** The projects of a server, and what it says about their IDs. */
export interface ProjectList {
  readonly projects: ProjectEntry[];
  /** Whether a project keeps its ID for good. */
  readonly idsLast: boolean;
}

export async function fetchProjects(network = BROWSER): Promise<ProjectList> {
  const { projectIdsLast } = await fetchSession(network);
  const projects = (await (await request(network, "/api/projects")).json()) as ProjectEntry[];
  return { projects, idsLast: projectIdsLast };
}

/** What a {@link ProjectClient} tells its user. */
export interface ProjectEvents {
  /** What the user is allowed to do. This comes before all else, and after each connection. */
  permissions(permissions: readonly string[]): void;

  /** Something about the project other than its drawings changed. */
  project(info: ProjectInfo): void;

  /**
   * There is something new to show for the drawing that was asked for: `null` if it is no longer in
   * the project.
   */
  drawing(id: string, scene: Scene | null): void;

  /** Whether changes arrive, and if they do not, why, unless that is not known yet. */
  connection(isLive: boolean, problem: string | null): void;

  /** The drawing that was asked for could not be loaded. */
  drawingProblem(id: string, problem: string): void;

  /**
   * The server has no project with the ID. This comes after {@link connection} says so, each time
   * before the server is asked again. Whoever knows what the server calls the project by now can
   * {@link ProjectClient.moveTo | go on} with that.
   *
   * `idsLast` is whether the server says that a project keeps its ID for good. A project that had
   * the ID is gone then, and whatever is where it was is another one.
   */
  unknown(idsLast: boolean): void;

  /**
   * The server does not know who is asking: nobody is signed in, or their session has ended.
   * It is not asked again until {@link ProjectClient.signedIn}, and commands without an answer are
   * kept until then. `hadSession` is whether the server knew who it was before.
   */
  signedOut(hadSession: boolean): void;

  /**
   * The server is not asked any more, as it would refuse whatever the user does: they may not
   * use it. Nothing comes after this.
   */
  ended(problem: string): void;
}

/** A command without an answer. */
interface Pending {
  readonly message: ClientMessage & { type: "command" };
  readonly resolve: () => void;
  readonly reject: (error: Error) => void;
}

interface KeptDrawing {
  scene: Scene;
  position: Position;
}

/** Follows a project and one of its drawings, and connects again whenever that is needed. */
export class ProjectClient {
  /** The ID of the project. */
  private project: string;
  private readonly events: ProjectEvents;
  private readonly network: Network;

  /** Whose commands these are, for undo. */
  private readonly author: string;
  /** By ID, the oldest first. */
  private readonly pending = new Map<string, Pending>();

  private info: ProjectInfo | null = null;
  /** The revision that the last request for the project is for. */
  private wantedInfo: Position | null = null;
  /** The connection for which the project is being requested. */
  private infoSocket: WebSocket | null = null;

  /** Those used last are at the end. */
  private readonly drawings = new Map<string, KeptDrawing>();
  private current: string | null = null;
  private socket: WebSocket | null = null;
  private delay = FIRST_DELAY;
  /** Counts the times that it connects, as only the last one counts. */
  private attempt = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private signs: ReturnType<typeof setInterval> | undefined;
  /** Renews the connection, where it ends otherwise. */
  private renewals: ReturnType<typeof setInterval> | undefined;
  private isClosed = false;
  /** Why, once it is. */
  private whyClosed = "The project was closed.";
  /** Whether it waits for somebody to sign in, and asks nothing until then. */
  private isSignedOut = false;
  /**
   * Who the server says is signed in: `null` where nobody signs in, and not set before it said
   * anything.
   */
  private user: string | null | undefined;

  /** Counts requests for drawings, as only the answer to the last one is of interest. */
  private request = 0;
  private isLoading = false;
  /** Whether to load the drawing once more if that fails. */
  private triesAgain = false;

  /** The instance that the connection is to, once the server has said it. */
  private instance: string | null = null;
  /** The latest revision of that from which the drawing could not be followed. */
  private refused = -1;
  /** How many scenes of the drawing in a row could not be followed either. */
  private useless = 0;

  /**
   * Follows the project with the ID `project`. With the same `author` as before, the user can still
   * undo what they did before.
   */
  constructor(project: string, events: ProjectEvents, author = randomId(), network = BROWSER) {
    this.author = author;
    this.project = project;
    this.events = events;
    this.network = network;
    events.connection(false, null);
    void this.connect();
  }

  /** Shows a drawing, and follows it instead of the one before. If it failed to load, tries again. */
  follow(id: string) {
    if (id === this.current) return this.retry();
    if (this.current !== null) this.send({ type: "unwatch", drawing: this.current });
    this.current = id;
    this.request++;
    this.isLoading = false;
    this.refused = -1;
    this.useless = 0;
    const kept = this.drawings.get(id);
    if (!kept) {
      void this.load(id);
      return;
    }
    this.keep(id, kept);
    this.events.drawing(id, kept.scene);
    this.watch();
  }

  /** Tries again to load the drawing that was asked for, if it is not there yet. */
  retry() {
    const { current } = this;
    if (current === null || this.drawings.has(current)) return;
    // The answer that is on its way may be from before whatever is the reason to try again.
    if (this.isLoading) this.triesAgain = true;
    else void this.load(current);
  }

  /**
   * Has the server do something. Fails with what it says if it refuses. By the time that this is
   * done, {@link ProjectEvents.drawing} was called with what changed in the drawing that is shown,
   * unless that has to be loaded again.
   *
   * If there is no connection, or it is lost, this waits for the next one.
   */
  run(command: Command): Promise<void> {
    const id = randomId();
    const message = { type: "command", id, author: this.author, command } as const;
    return new Promise((resolve, reject) => {
      if (this.isClosed) return reject(new Error(this.whyClosed));
      this.pending.set(id, { message, resolve, reject });
      this.send(message);
    });
  }

  /** What there is to know about an item, or `null` if it is not there. */
  async item(drawing: string, item: string): Promise<ItemInfo | null> {
    try {
      const parameters = { project: this.project, drawing, item };
      const response = await request(this.network, "/api/item", parameters);
      return (await response.json()) as ItemInfo;
    } catch (error) {
      if (error instanceof ServerError && error.status === 404) return null;
      throw error;
    }
  }

  /** The symbols that fit best to what the user typed. */
  async symbols(search: string): Promise<SymbolInfo[]> {
    const parameters = { project: this.project, search };
    return (await (await request(this.network, "/api/symbols", parameters)).json()) as SymbolInfo[];
  }

  /** What an item would look like. */
  async preview(item: NewItem): Promise<Scene> {
    const parameters = { project: this.project, item: JSON.stringify(item) };
    const response = await request(this.network, "/api/preview", parameters);
    return decodeScene(new Uint8Array(await response.arrayBuffer()));
  }

  /**
   * Goes on with another ID for the same project. A server without a catalog gives a project a new
   * one each time that it starts. Commands without an answer are sent again, as after any lost
   * connection.
   */
  moveTo(project: string) {
    if (this.isClosed || project === this.project) return;
    this.project = project;
    // A connection is to the project with the old ID, which the server knows, so it is left alone.
    // Without a session, the server is asked once there is one.
    if (this.socket || this.isSignedOut) return;
    clearTimeout(this.timer);
    this.delay = FIRST_DELAY;
    void this.connect();
  }

  close() {
    this.isClosed = true;
    for (const { reject } of this.pending.values()) reject(new Error(this.whyClosed));
    this.pending.clear();
    this.request++;
    clearTimeout(this.timer);
    clearInterval(this.signs);
    clearInterval(this.renewals);
    this.socket?.close();
  }

  /**
   * Goes on after somebody signed in. If that is somebody else than before, the commands without
   * an answer are dropped, as they would be carried out in the wrong name.
   */
  signedIn() {
    if (this.isClosed || !this.isSignedOut) return;
    this.isSignedOut = false;
    this.delay = FIRST_DELAY;
    this.events.connection(false, null);
    void this.connect();
  }

  /** Stops until somebody has signed in, as the server answers nothing before that. */
  private waitForSignIn() {
    if (this.isClosed || this.isSignedOut) return;
    this.isSignedOut = true;
    // What is still on its way is from before.
    this.attempt++;
    clearTimeout(this.timer);
    // A browser can take long to say that a connection is closed if the other end is gone, and
    // somebody can have signed in by then. So this does not wait for that.
    const socket = this.leave();
    socket?.close();
    this.events.signedOut(this.user !== undefined);
  }

  /** Stops for good, as the server would refuse whatever the user does about it. */
  private end(problem: string) {
    if (this.isClosed) return;
    this.whyClosed = problem;
    this.close();
    this.events.ended(problem);
  }

  private async connect() {
    const attempt = ++this.attempt;
    const isOutdated = () => this.isClosed || attempt !== this.attempt;
    let session: SessionInfo | null = null;
    try {
      session = await fetchSession(this.network);
      // Unlike this, a WebSocket would not say why it failed.
      const info = await this.fetchInfo();
      if (isOutdated()) return;
      const user = session.user?.id ?? null;
      if (this.user !== undefined && this.user !== user) {
        for (const { reject } of this.pending.values()) reject(new Error(OTHER_USER));
        this.pending.clear();
      }
      this.user = user;
      this.events.permissions(session.permissions);
      this.showInfo(info);
    } catch (error) {
      if (isOutdated()) return;
      // To ask again changes nothing about who is asking. That they may not use the server only
      // shows in what it says about itself: for a project, 403 is also for files that the server
      // may not read, which can pass.
      const status = error instanceof ServerError ? error.status : 0;
      if (status === 401) return this.waitForSignIn();
      if (status === 403 && session === null) return this.end(messageOf(error));
      // A server without a catalog only knows the ID until it stops. The project can also be gone
      // for now, and then the ID is good again once it is back, so the server is asked again.
      // Only the answer about the project says this: 404 for the session is from something on
      // the way to the server, which says nothing about its projects.
      const isUnknown = session !== null && error instanceof ServerError && error.status === 404;
      const idsLast = session?.projectIdsLast === true;
      const unknown = idsLast ? GONE_PROJECT : UNKNOWN_PROJECT;
      this.connectLater(isUnknown ? unknown : messageOf(error));
      if (isUnknown) this.events.unknown(idsLast);
      return;
    }

    const query = new URLSearchParams({ project: this.project });
    const socket = this.network.connect(`/api/live?${query}`);
    socket.binaryType = "arraybuffer";
    this.socket = socket;
    socket.onopen = () => {
      if (this.isClosed) return socket.close();
      this.delay = FIRST_DELAY;
      this.events.connection(true, null);
      this.watch();
      this.retry();
      // What came of these is not known. The server does not do anything twice.
      for (const { message } of this.pending.values()) this.send(message);
      // To follow a drawing again from where it is changes nothing.
      this.signs = setInterval(() => this.watch(), SIGN_OF_LIFE);
    };
    socket.onmessage = ({ data }) => {
      if (this.isClosed || socket !== this.socket) return;
      if (typeof data === "string") this.receive(JSON.parse(data) as ServerMessage);
      else this.change(data as ArrayBuffer);
    };
    socket.onclose = () => {
      // One that was left says nothing about the one after it.
      if (socket !== this.socket) return;
      this.leave();
      this.connectLater("The connection to the server was lost.");
    };
  }

  /** Has no connection from here on. Gives the one that there was, which can still be open. */
  private leave(): WebSocket | null {
    const { socket } = this;
    this.socket = null;
    // The next one can be to another instance.
    this.instance = null;
    this.refused = -1;
    this.useless = 0;
    clearInterval(this.signs);
    clearInterval(this.renewals);
    return socket;
  }

  private connectLater(problem: string) {
    if (this.isClosed) return;
    this.events.connection(false, problem);
    // Not all at the same time after the server was started again.
    this.timer = setTimeout(() => void this.connect(), this.delay * (0.75 + Math.random() / 2));
    this.delay = Math.min(this.delay * 2, LONGEST_DELAY);
  }

  private send(message: ClientMessage) {
    // If there is no connection, the next one starts with what is current then.
    if (this.socket?.readyState === 1) this.socket.send(JSON.stringify(message));
  }

  private watch() {
    const { current } = this;
    const kept = current === null ? undefined : this.drawings.get(current);
    if (current !== null && kept) this.send({ type: "watch", drawing: current, ...kept.position });
  }

  private receive(message: ServerMessage) {
    switch (message.type) {
      case "project": {
        const { instance, revision } = message;
        this.wantedInfo = { instance, revision };
        this.instance = instance;
        // The drawing can be back since the server said that it is gone.
        if (this.hasInfo(message)) this.retryListed();
        else void this.loadInfo();
        return;
      }
      case "reload":
        this.reload(message.drawing);
        return;
      case "gone":
        this.drawings.delete(message.drawing);
        if (message.drawing !== this.current) return;
        // What is still being loaded is from before that.
        this.request++;
        this.isLoading = false;
        this.events.drawing(message.drawing, null);
        return;
      case "done":
        this.pending.get(message.id)?.resolve();
        this.pending.delete(message.id);
        return;
      case "rejected":
        this.pending.get(message.id)?.reject(new Error(message.error));
        this.pending.delete(message.id);
        return;
      case "connection":
        clearInterval(this.renewals);
        this.renewals = setInterval(() => void this.renew(message.id), message.renewEvery * 1000);
        return;
      case "signInAgain":
        // Whether that is so shows when the server is asked again. It also says this when what
        // renews the connection did not arrive, and there can be another session by now.
        this.socket?.close();
        return;
      case "noLongerAllowed":
        this.end(message.error);
        return;
    }
  }

  /**
   * Shows the server that there still is a session, which a connection does not: what is on the
   * way to the server only looks at who somebody is when it opens.
   */
  private async renew(connection: string) {
    try {
      await request(this.network, "/api/renew", { connection }, "POST");
    } catch (error) {
      // Anything else than this can be over the next time, and the server closes a connection
      // that it no longer knows.
      if (error instanceof ServerError && error.status === 401) this.waitForSignIn();
    }
  }

  private async fetchInfo(): Promise<ProjectInfo> {
    const response = await request(this.network, "/api/project", { project: this.project });
    return (await response.json()) as ProjectInfo;
  }

  private hasInfo({ instance, revision }: Position): boolean {
    return this.info?.instance === instance && this.info.revision >= revision;
  }

  private showInfo(info: ProjectInfo) {
    // Answers can overtake each other.
    if (this.hasInfo(info)) return;
    this.info = info;
    this.events.project(info);
  }

  /** Requests the project, and again if it has changed by the time that the answer is there. */
  private async loadInfo() {
    const { socket } = this;
    if (this.infoSocket === socket) return;
    this.infoSocket = socket;
    // Another connection starts with what is current then.
    const isOutdated = () => this.isClosed || socket !== this.socket;
    try {
      while (this.wantedInfo && !this.hasInfo(this.wantedInfo)) {
        const wanted = this.wantedInfo;
        const info = await this.fetchInfo();
        if (isOutdated()) return;
        this.showInfo(info);
        // The answer is never from before the request, so asking again would not help.
        if (wanted === this.wantedInfo) break;
      }
      this.retryListed();
    } catch {
      // This also says why, if it is still so then.
      if (!isOutdated()) socket?.close();
    } finally {
      if (this.infoSocket === socket) this.infoSocket = null;
    }
  }

  /** Tries again to load the drawing if the project has it: it may be back, or it may work now. */
  private retryListed() {
    if (this.info?.drawings.some(({ id }) => id === this.current)) this.retry();
  }

  private change(message: ArrayBuffer) {
    const { drawing, from, revision, change } = decodeUpdate(message);
    const kept = this.drawings.get(drawing);
    // Changes can still arrive that were sent before the server heard that they are not wanted.
    if (!kept || revision <= kept.position.revision) return;
    try {
      if (from > kept.position.revision) throw new SceneError("a change is missing");
      const scene = changeScene(kept.scene, change);
      this.drawings.set(drawing, { scene, position: { ...kept.position, revision } });
      if (drawing === this.current) this.events.drawing(drawing, scene);
    } catch (error) {
      if (!(error instanceof SceneError)) throw error;
      this.reload(drawing);
    }
  }

  /** Loads a drawing again that cannot be followed from where it is. */
  private reload(id: string) {
    const position = this.drawings.get(id)?.position;
    this.drawings.delete(id);
    if (id !== this.current) return;
    if (position && position.instance === this.instance) {
      this.refused = Math.max(this.refused, position.revision);
    }
    void this.load(id, this.useless && FIRST_DELAY * 2 ** (this.useless - 1));
  }

  /**
   * Fails if the server keeps sending scenes that cannot be followed, as from another server or an
   * old copy. Each would only lead to the next request.
   */
  private checkProgress({ instance, revision }: Position) {
    const isUseful =
      this.instance === null || (instance === this.instance && revision > this.refused);
    this.useless = isUseful ? 0 : this.useless + 1;
    // A few can be right: the server may have been started again before the old connection is
    // closed, or may have said several times that the drawing has to be loaded.
    if (this.useless < MAX_USELESS) return;
    this.useless = 0;
    throw new Error(
      "The drawing could not be loaded: what arrives is an old copy, or from another server.",
    );
  }

  /** Loads a drawing after so many milliseconds, unless there is another request before that. */
  private async load(id: string, delay = 0) {
    const number = ++this.request;
    this.isLoading = true;
    const isOutdated = () => number !== this.request;
    if (delay > 0) {
      await new Promise((resolve) => setTimeout(resolve, delay));
      if (isOutdated()) return;
    }
    this.triesAgain = false;
    try {
      const parameters = { project: this.project, drawing: id };
      const response = await request(this.network, "/api/scene", parameters);
      // An answer that is not read to its end keeps its connection, and browsers only have a few.
      const body = await response.arrayBuffer();
      const position = positionOf(response);
      const scene = decodeScene(new Uint8Array(body));
      if (isOutdated()) return;
      this.checkProgress(position);
      this.keep(id, { scene, position });
      this.events.drawing(id, scene);
      this.watch();
    } catch (error) {
      // After the connection was lost, this is tried again once there is another.
      if (isOutdated()) return;
      if (this.triesAgain) void this.load(id);
      // The drawing is loaded once somebody has signed in, and the page says that instead.
      else if (error instanceof ServerError && error.status === 401) this.waitForSignIn();
      else this.events.drawingProblem(id, messageOf(error));
    } finally {
      if (!isOutdated()) this.isLoading = false;
    }
  }

  private keep(id: string, drawing: KeptDrawing) {
    this.drawings.delete(id);
    this.drawings.set(id, drawing);
    const [oldest] = this.drawings.keys();
    if (this.drawings.size > KEPT_DRAWINGS && oldest !== undefined) this.drawings.delete(oldest);
  }
}

export function messageOf(error: unknown): string {
  // What `fetch` says is different in each browser, and of no use to people.
  if (error instanceof TypeError) return "The server cannot be reached.";
  return error instanceof Error ? error.message : String(error);
}
