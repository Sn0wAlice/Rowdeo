// The words of the page about accounts, and what each one offers. No page and no VS Code here.

import type {
  Access,
  AccessChange,
  AccessReview,
  Account,
  AccountKind,
  Right,
  Who,
} from "../src/messages.ts";

export const KINDS: Record<AccountKind, string> = {
  user: "User",
  role: "Role",
  login: "Login",
  serverRole: "Server Role",
  everyone: "Everyone",
};

const GROUPS: [string, AccountKind[]][] = [
  ["Logins", ["login"]],
  ["Users", ["user"]],
  ["Roles", ["role", "everyone"]],
  ["Server Roles", ["serverRole"]],
];

export const nameOf = ({ name, place }: Who): string =>
  place === null ? name : `${name} @ ${place}`;

/** As in a sentence. */
export const called = (who: Who): string =>
  `${who.kind === "everyone" ? "role" : KINDS[who.kind].toLowerCase()} ${nameOf(who)}`;

export const keyOf = ({ kind, name, place }: Who): string => JSON.stringify([kind, name, place]);

/** What the server made for itself comes last, apart. */
export function grouped(accounts: Account[], text: string): [string, Account[]][] {
  const wanted = text.trim().toLowerCase();
  const found = accounts.filter(({ who }) => nameOf(who).toLowerCase().includes(wanted));
  // The one of this connection is worth seeing, even when nobody can change it.
  const builtIn = ({ fixed, me }: Account): boolean => fixed !== null && !me;
  const own = found.filter((account) => !builtIn(account));
  return [
    ...GROUPS.map(([label, kinds]): [string, Account[]] => [
      label,
      own.filter(({ who }) => kinds.includes(who.kind)),
    ]),
    ["Built-in", found.filter(builtIn)] as [string, Account[]],
  ].filter(([, group]) => group.length > 0);
}

/** On its line. */
export function facts({ facts: known, roles, me }: Account): string {
  const first = roles.slice(0, 3).map(({ role }) => nameOf(role));
  const more = roles.length - first.length;
  return [
    ...(me ? ["used by this connection"] : []),
    ...(first.length > 0
      ? [`in ${first.join(", ")}${more > 0 ? ` and ${String(more)} more` : ""}`]
      : []),
    ...known,
  ].join(" · ");
}

export type Offer = "grant" | "join" | "password" | "drop";

export function offers({ who, fixed, me }: Account, { makers, scopes }: Access): Offer[] {
  if (fixed !== null) {
    return [];
  }
  const maker = makers.find(({ kind }) => kind === who.kind);
  const is = (offer: Offer, there: boolean): Offer[] => (there ? [offer] : []);
  const real = who.kind !== "everyone";
  return [
    ...is(
      "grant",
      scopes.some(({ to }) => to.includes(who.kind)),
    ),
    ...is("join", real),
    ...is("password", maker !== undefined && maker.password !== "none"),
    ...is("drop", real && !me),
  ];
}

export const OFFERS: Record<Offer, string> = {
  grant: "Give a Right…",
  join: "Add to a Role…",
  password: "Change Password…",
  drop: "Drop…",
};

/** Those that `account` can still be put in. */
export function joinable(account: Account, accounts: Account[]): Account[] {
  const server = account.who.kind === "login" || account.who.kind === "serverRole";
  const already = new Set([account.who, ...account.roles.map(({ role }) => role)].map(keyOf));
  // PostgreSQL also puts a role in a user, but few people want that.
  return accounts.filter(
    ({ who }) => who.kind === (server ? "serverRole" : "role") && !already.has(keyOf(who)),
  );
}

export const rightText = ({ privileges, denied, grantable }: Right): string =>
  `${denied ? "Forbidden: " : ""}${privileges.join(", ")}${grantable ? " · can give it to others" : ""}`;

const VERBS: Record<AccessChange["type"], string> = {
  create: "Create",
  drop: "Drop",
  password: "Change Password",
  join: "Add",
  leave: "Remove",
  wake: "Make Active",
  grant: "Give",
  revoke: "Take Back",
};

function asked(change: AccessChange): string {
  const who = called(change.who);
  switch (change.type) {
    case "create":
      return `Create the ${who}`;
    case "drop":
      return `Drop the ${who}`;
    case "password":
      return `Change the password of the ${who}`;
    case "join":
      return `Add the ${who} to the ${called(change.role)}`;
    case "leave":
      return `Remove the ${who} from the ${called(change.role)}`;
    case "wake":
      return `Make the ${called(change.role)} active for the ${who}`;
    case "grant":
      return `Give this right to the ${who}`;
    case "revoke":
      return `Take this right back from the ${who}`;
  }
}

/** The statement is always the last part. */
export function question(
  change: AccessChange,
  { sql, notes, hides }: AccessReview,
  connection: string,
): { message: string; detail: string; button: string } {
  return {
    message: `${asked(change)}?`,
    detail: [
      `Connection: ${connection}`,
      ...(change.type === "drop" ? ["This cannot be undone."] : []),
      ...notes,
      ...(hides ? ["The password is hidden here. Nothing else differs from what runs."] : []),
      sql,
    ].join("\n\n"),
    button: VERBS[change.type],
  };
}

export function done(change: AccessChange, connection: string): string {
  const who = called(change.who);
  const what = {
    create: `Created the ${who}`,
    drop: `Dropped the ${who}`,
    password: `Changed the password of the ${who}`,
    join: `Added the ${who} to a role`,
    leave: `Removed the ${who} from a role`,
    wake: `Made a role active for the ${who}`,
    grant: `Gave a right to the ${who}`,
    revoke: `Took a right back from the ${who}`,
  }[change.type];
  return `${what} on ${connection}.`;
}
