import type {
  Brief,
  BriefAcceptanceCriterion,
  BriefAffectedRepo,
  BriefQuestion,
  BriefUseCase,
  BriefVersion,
  VerificationMethod,
} from "protocol-ts";

const VERIFICATION_METHODS = new Set<VerificationMethod>([
  "unit",
  "integration",
  "e2e",
  "playwright",
  "maestro",
  "manual",
]);

export interface RepoSelectionDiff {
  same: boolean;
  missing: string[];
  extra: string[];
}

export interface BriefFieldChange {
  field: string;
  detail: string;
}

export const REPO_SELECTION_PREFIX = "Selección de repositorios afectados:";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function asString(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function asBoolean(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

function asStringList(value: unknown): string[] | null {
  if (
    !Array.isArray(value) ||
    !value.every((item) => typeof item === "string")
  ) {
    return null;
  }
  return value;
}

function asAffectedRepo(value: unknown): BriefAffectedRepo | null {
  if (!isRecord(value)) {
    return null;
  }
  const repo = asString(value.repo);
  const reason = asString(value.reason);
  const changes = asStringList(value.changes);
  if (repo === null || reason === null || changes === null) {
    return null;
  }
  return { repo, reason, changes };
}

function asUseCase(value: unknown): BriefUseCase | null {
  if (!isRecord(value)) {
    return null;
  }
  const title = asString(value.title);
  const description = asString(value.description);
  const edgeCase = asBoolean(value.edgeCase);
  if (title === null || description === null || edgeCase === null) {
    return null;
  }
  return { title, description, edgeCase };
}

function asCriterion(value: unknown): BriefAcceptanceCriterion | null {
  if (!isRecord(value)) {
    return null;
  }
  const id = asString(value.id);
  const statement = asString(value.statement);
  const verification = asString(value.verification);
  if (
    id === null ||
    statement === null ||
    verification === null ||
    !VERIFICATION_METHODS.has(verification as VerificationMethod)
  ) {
    return null;
  }
  return {
    id,
    statement,
    verification: verification as VerificationMethod,
  };
}

function asQuestion(value: unknown): BriefQuestion | null {
  if (!isRecord(value)) {
    return null;
  }
  const id = asString(value.id);
  const question = asString(value.question);
  const why = asString(value.why);
  if (id === null || question === null || why === null) {
    return null;
  }
  const options = value.options;
  if (options === undefined || options === null) {
    return { id, question, why };
  }
  const parsed = asStringList(options);
  if (parsed === null) {
    return null;
  }
  return { id, question, why, options: parsed };
}

export function briefFromUnknown(value: unknown): Brief | null {
  if (!isRecord(value)) {
    return null;
  }
  const summary = asString(value.summary);
  if (summary === null || !Array.isArray(value.affectedRepos)) {
    return null;
  }
  const affectedRepos: BriefAffectedRepo[] = [];
  for (const item of value.affectedRepos) {
    const repo = asAffectedRepo(item);
    if (repo === null) {
      return null;
    }
    affectedRepos.push(repo);
  }
  if (
    !Array.isArray(value.useCases) ||
    !Array.isArray(value.acceptanceCriteria)
  ) {
    return null;
  }
  const useCases: BriefUseCase[] = [];
  for (const item of value.useCases) {
    const useCase = asUseCase(item);
    if (useCase === null) {
      return null;
    }
    useCases.push(useCase);
  }
  const acceptanceCriteria: BriefAcceptanceCriterion[] = [];
  for (const item of value.acceptanceCriteria) {
    const criterion = asCriterion(item);
    if (criterion === null) {
      return null;
    }
    acceptanceCriteria.push(criterion);
  }
  const questionsValue = value.questions;
  if (!Array.isArray(questionsValue)) {
    return null;
  }
  const questions: BriefQuestion[] = [];
  for (const item of questionsValue) {
    const question = asQuestion(item);
    if (question === null) {
      return null;
    }
    questions.push(question);
  }
  const suggested = value.suggestedTemplate;
  const brief: Brief = {
    affectedRepos,
    summary,
    useCases,
    acceptanceCriteria,
    questions,
  };
  if (typeof suggested === "string") {
    brief.suggestedTemplate = suggested;
  }
  return brief;
}

/** Accepts a `brief_version` payload and ignores anything that is not a brief. */
export function briefVersionFromPayload(payload: unknown): BriefVersion | null {
  if (!isRecord(payload)) {
    return null;
  }
  const version = payload.version;
  const createdAt = asString(payload.createdAt);
  const brief = briefFromUnknown(payload.brief);
  if (
    typeof version !== "number" ||
    !Number.isInteger(version) ||
    createdAt === null ||
    brief === null
  ) {
    return null;
  }
  const approvedAt = payload.approvedAt;
  const parsed: BriefVersion = { version, brief, createdAt };
  if (typeof approvedAt === "string") {
    parsed.approvedAt = approvedAt;
  } else if (approvedAt === null) {
    parsed.approvedAt = null;
  }
  return parsed;
}

export function deltaTextFromAgentPayload(payload: unknown): string | null {
  if (!isRecord(payload)) {
    return null;
  }
  if (payload.type !== "message_delta") {
    return null;
  }
  return asString(payload.text);
}

export function repoSelectionMessage(names: readonly string[]): string {
  return `${REPO_SELECTION_PREFIX} ${names.join(", ")}`;
}

export function diffRepoNames(
  requested: readonly string[],
  confirmed: readonly string[],
): RepoSelectionDiff {
  const confirmedSet = new Set(confirmed);
  const requestedSet = new Set(requested);
  const missing = requested.filter((name) => !confirmedSet.has(name));
  const extra = confirmed.filter((name) => !requestedSet.has(name));
  return {
    same: missing.length === 0 && extra.length === 0,
    missing,
    extra,
  };
}

export function orderedRepoSelection(
  catalog: readonly string[],
  selected: readonly string[],
): string[] {
  const selectedSet = new Set(selected);
  return catalog.filter((name) => selectedSet.has(name));
}

/**
 * Returns the next selection, or null when the workspace still has repos and
 * the toggle would leave the brief with none (an empty list means "all repos").
 */
export function toggleRepoSelection(
  catalog: readonly string[],
  selected: readonly string[],
  repo: string,
  workspaceHasRepos: boolean,
): string[] | null {
  const current = orderedRepoSelection(catalog, selected);
  if (current.includes(repo)) {
    if (workspaceHasRepos && current.length <= 1) {
      return null;
    }
    return current.filter((name) => name !== repo);
  }
  if (!catalog.includes(repo)) {
    return orderedRepoSelection([...catalog, repo], [...current, repo]);
  }
  return orderedRepoSelection(catalog, [...current, repo]);
}

function repoKey(repo: BriefAffectedRepo): string {
  return `${repo.repo}|${repo.reason}|${repo.changes.join("||")}`;
}

function useCaseKey(useCase: BriefUseCase): string {
  return `${useCase.title}|${useCase.description}|${useCase.edgeCase ? "edge" : "main"}`;
}

function criterionKey(criterion: BriefAcceptanceCriterion): string {
  return `${criterion.id}|${criterion.statement}|${criterion.verification}`;
}

function questionKey(question: BriefQuestion): string {
  return `${question.id}|${question.question}|${question.why}`;
}

function addedRemoved(
  field: string,
  previous: readonly string[],
  next: readonly string[],
): BriefFieldChange | null {
  const previousSet = new Set(previous);
  const nextSet = new Set(next);
  const added = next.filter((item) => !previousSet.has(item));
  const removed = previous.filter((item) => !nextSet.has(item));
  if (added.length === 0 && removed.length === 0) {
    return null;
  }
  const parts: string[] = [];
  if (added.length > 0) {
    parts.push(`+ ${added.join(", ")}`);
  }
  if (removed.length > 0) {
    parts.push(`- ${removed.join(", ")}`);
  }
  return { field, detail: parts.join("; ") };
}

/** Field-level diff between two persisted briefs. */
export function diffBriefs(previous: Brief, next: Brief): BriefFieldChange[] {
  const changes: BriefFieldChange[] = [];
  if (previous.summary !== next.summary) {
    changes.push({ field: "summary", detail: next.summary });
  }
  const repos = addedRemoved(
    "affectedRepos",
    previous.affectedRepos.map(repoKey),
    next.affectedRepos.map(repoKey),
  );
  if (repos !== null) {
    changes.push(repos);
  }
  const useCases = addedRemoved(
    "useCases",
    previous.useCases.map(useCaseKey),
    next.useCases.map(useCaseKey),
  );
  if (useCases !== null) {
    changes.push(useCases);
  }
  const criteria = addedRemoved(
    "acceptanceCriteria",
    previous.acceptanceCriteria.map(criterionKey),
    next.acceptanceCriteria.map(criterionKey),
  );
  if (criteria !== null) {
    changes.push(criteria);
  }
  const questions = addedRemoved(
    "questions",
    previous.questions.map(questionKey),
    next.questions.map(questionKey),
  );
  if (questions !== null) {
    changes.push(questions);
  }
  return changes;
}

export function formatAnswers(
  questions: readonly BriefQuestion[],
  answers: Readonly<Record<string, string>>,
): string | null {
  const linesOut: string[] = [];
  for (const question of questions) {
    const answer = answers[question.id]?.trim() ?? "";
    if (answer.length === 0) {
      return null;
    }
    linesOut.push(`${question.id}: ${answer}`);
  }
  return linesOut.join("\n");
}

export function catalogRepos(
  workspaceNames: readonly string[],
  briefRepos: readonly string[],
): string[] {
  const seen = new Set<string>();
  const names: string[] = [];
  for (const name of [...workspaceNames, ...briefRepos]) {
    if (name.length === 0 || seen.has(name)) {
      continue;
    }
    seen.add(name);
    names.push(name);
  }
  return names;
}
