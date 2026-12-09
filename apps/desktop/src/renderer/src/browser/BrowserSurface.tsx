import { ArrowLeft, ArrowRight, Crosshair, RotateCw } from "lucide-react";
import type { ReportCriterion } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import { Button, Input, Select, Textarea } from "ui";
import type { BrowserPick, BrowserState } from "../../../shared/kern-api";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, useWorkspace } from "../kernd-data";
import { useFeatureRepos } from "../repo-view/use-feature-repos";
import {
  DEVICE_SIZES,
  type DevicePreset,
  describePick,
  deviceBounds,
  localServiceUrl,
} from "./browser-model";

const DEVICES: DevicePreset[] = ["desktop", "tablet", "phone"];

export interface BrowserSurfaceProps {
  workspaceId: string | null;
  featureId: string | null;
}

export function BrowserSurface({
  workspaceId,
  featureId,
}: BrowserSurfaceProps) {
  const { t } = useI18n();
  const browser = window.kern?.browser;
  const workspace = useWorkspace(workspaceId);
  const { repos, deliveryRevision } = useFeatureRepos(workspaceId, featureId);
  const areaRef = useRef<HTMLDivElement | null>(null);
  const [state, setState] = useState<BrowserState | null>(null);
  const [address, setAddress] = useState("");
  const [device, setDevice] = useState<DevicePreset>("desktop");
  const [picking, setPicking] = useState(false);
  const [pick, setPick] = useState<BrowserPick | null>(null);
  const [note, setNote] = useState("");
  const [criteria, setCriteria] = useState<ReportCriterion[]>([]);
  const [criterionId, setCriterionId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [targetRepo, setTargetRepo] = useState<string | null>(null);

  const currentBounds = useCallback(() => {
    const element = areaRef.current;
    if (element === null) {
      return null;
    }
    const box = element.getBoundingClientRect();
    return deviceBounds(
      { x: box.x, y: box.y, width: box.width, height: box.height },
      device,
    );
  }, [device]);

  useEffect(() => {
    if (browser === undefined) {
      return;
    }
    const off = browser.onState((next) => {
      setState(next);
      if (next.open && next.url.length > 0) {
        setAddress(next.url);
      }
    });
    return () => {
      off();
      void browser.close();
    };
  }, [browser]);

  // The native view is placed over the empty area; it follows the area.
  useEffect(() => {
    const element = areaRef.current;
    if (browser === undefined || element === null || state?.open !== true) {
      return;
    }
    const place = (): void => {
      const bounds = currentBounds();
      if (bounds !== null) {
        browser.setBounds(bounds);
      }
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(element);
    window.addEventListener("resize", place);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", place);
    };
  }, [browser, state?.open, currentBounds]);

  if (browser === undefined) {
    return (
      <p
        role="note"
        className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
      >
        {t("browser.webOnly")}
      </p>
    );
  }

  async function go(raw: string): Promise<void> {
    const bounds = currentBounds();
    if (browser === undefined || bounds === null) {
      return;
    }
    setNotice(null);
    setErrorText(null);
    const next =
      state?.open === true
        ? await browser.navigate(raw)
        : await browser.open(raw, bounds);
    setState(next);
  }

  async function startPick(): Promise<void> {
    if (browser === undefined) {
      return;
    }
    setPicking(true);
    setNotice(null);
    setErrorText(null);
    try {
      const result = await browser.pickElement();
      setPick(result);
      if (result !== null && featureId !== null) {
        void getKerndClient()
          .request("feature.report", { featureId })
          .then((report) => {
            setCriteria(report.criteria);
            setCriterionId(report.criteria[0]?.criterionId ?? null);
          })
          .catch(() => setCriteria([]));
      }
    } finally {
      setPicking(false);
    }
  }

  async function startService(repoId: string): Promise<void> {
    const repo = workspace.data?.repositories.find(
      (candidate) => candidate.id === repoId,
    );
    if (repo === undefined || repo.port === undefined || repo.port === null) {
      return;
    }
    setErrorText(null);
    try {
      if (repo.commands.start) {
        const opened = await getKerndClient().request("terminal.open", {
          workspaceId: repo.workspaceId,
          repoId,
          ...(featureId !== null ? { featureId } : {}),
          cols: 100,
          rows: 24,
        });
        await getKerndClient().request("terminal.write", {
          sessionId: opened.session.id,
          text: `${repo.commands.start}\n`,
        });
      }
      await go(localServiceUrl(repo.port));
    } catch (error) {
      setErrorText(t(mapKerndErrorToI18nKey(error)));
    }
  }

  const repoForRequest = targetRepo ?? repos[0]?.id ?? null;

  async function attach(kind: "change" | "criterion"): Promise<void> {
    if (pick === null || featureId === null || deliveryRevision === null) {
      return;
    }
    setBusy(true);
    setErrorText(null);
    try {
      const text = describePick(pick, note);
      if (kind === "change") {
        await getKerndClient().request("feature.request_change", {
          featureId,
          revision: deliveryRevision,
          description: text,
          ...(repoForRequest !== null ? { repoId: repoForRequest } : {}),
        });
      } else if (criterionId !== null) {
        await getKerndClient().request("feature.reject_criterion", {
          featureId,
          revision: deliveryRevision,
          criterionId,
          reason: text,
        });
      }
      setNotice(
        t(kind === "change" ? "browser.sentChange" : "browser.sentReject"),
      );
      setPick(null);
      setNote("");
    } catch (error) {
      setErrorText(t(mapKerndErrorToI18nKey(error)));
    } finally {
      setBusy(false);
    }
  }

  const services = (workspace.data?.repositories ?? []).filter(
    (repo) => repo.port !== undefined && repo.port !== null,
  );
  const canAttach = featureId !== null && deliveryRevision !== null;

  return (
    <div className="flex flex-col gap-[var(--kern-space-3)]">
      <div className="flex items-center gap-[var(--kern-space-1)]">
        <Button
          size="sm"
          variant="ghost"
          aria-label={t("browser.back")}
          disabled={state?.canGoBack !== true}
          onClick={() => void browser.back().then(setState)}
        >
          <ArrowLeft aria-hidden size={16} />
        </Button>
        <Button
          size="sm"
          variant="ghost"
          aria-label={t("browser.forward")}
          disabled={state?.canGoForward !== true}
          onClick={() => void browser.forward().then(setState)}
        >
          <ArrowRight aria-hidden size={16} />
        </Button>
        <Button
          size="sm"
          variant="ghost"
          aria-label={t("browser.reload")}
          disabled={state?.open !== true}
          onClick={() => void browser.reload().then(setState)}
        >
          <RotateCw aria-hidden size={16} />
        </Button>
        <form
          className="min-w-0 flex-1"
          onSubmit={(event) => {
            event.preventDefault();
            void go(address);
          }}
        >
          <Input
            aria-label={t("browser.url")}
            placeholder="localhost:3000"
            value={address}
            onChange={(event) => setAddress(event.target.value)}
          />
        </form>
      </div>
      <div className="flex flex-wrap items-center gap-[var(--kern-space-1)]">
        <fieldset
          aria-label={t("browser.deviceLabel")}
          className="m-0 min-w-0 border-0 p-0 flex gap-[var(--kern-space-1)]"
        >
          {DEVICES.map((preset) => (
            <Button
              key={preset}
              size="sm"
              variant={preset === device ? "secondary" : "ghost"}
              aria-pressed={preset === device}
              onClick={() => setDevice(preset)}
            >
              {t(`browser.device.${preset}` as const)}
              {DEVICE_SIZES[preset] !== null
                ? ` ${DEVICE_SIZES[preset]?.width}`
                : ""}
            </Button>
          ))}
        </fieldset>
        <Button
          size="sm"
          variant="ghost"
          disabled={state?.open !== true || picking}
          onClick={() => void startPick()}
        >
          <Crosshair aria-hidden size={16} />{" "}
          {picking ? t("browser.picking") : t("browser.pick")}
        </Button>
        {picking ? (
          <Button
            size="sm"
            variant="ghost"
            onClick={() => browser.cancelPick()}
          >
            {t("browser.cancelPick")}
          </Button>
        ) : null}
      </div>
      {services.length > 0 ? (
        <fieldset
          aria-label={t("browser.services")}
          className="m-0 min-w-0 border-0 p-0 flex flex-wrap gap-[var(--kern-space-1)]"
        >
          {services.map((repo) => (
            <Button
              key={repo.id}
              size="sm"
              variant="secondary"
              onClick={() => void startService(repo.id)}
            >
              {t(
                repo.commands.start
                  ? "browser.startService"
                  : "browser.openService",
                { name: repo.name, port: repo.port ?? 0 },
              )}
            </Button>
          ))}
        </fieldset>
      ) : null}
      {state?.error ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {state.error === "invalid-url"
            ? t("browser.invalidUrl")
            : t("browser.loadFailed", { reason: state.error })}
        </p>
      ) : null}
      <div
        ref={areaRef}
        data-testid="browser-area"
        className="h-[60vh] min-h-64 rounded-[var(--kern-radius-sm)] border border-dashed border-[var(--kern-color-border)]"
      >
        {state?.open !== true ? (
          <p className="p-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("browser.empty")}
          </p>
        ) : null}
      </div>
      {pick !== null ? (
        <section
          aria-label={t("browser.picked", { selector: pick.selector })}
          className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border)] p-[var(--kern-space-2)]"
        >
          <code className="break-all text-[length:var(--kern-font-size-xs)]">
            {pick.selector}
          </code>
          {pick.cropPngBase64 !== null ? (
            <img
              alt={t("browser.cropAlt")}
              src={`data:image/png;base64,${pick.cropPngBase64}`}
              className="max-h-32 self-start rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border)]"
            />
          ) : null}
          <Textarea
            aria-label={t("browser.note")}
            placeholder={t("browser.note")}
            value={note}
            onChange={(event) => setNote(event.target.value)}
          />
          {repos.length > 1 ? (
            <Select
              aria-label={t("browser.targetRepo")}
              value={repoForRequest ?? ""}
              onValueChange={setTargetRepo}
              options={repos.map((repo) => ({
                value: repo.id,
                label: repo.name,
              }))}
            />
          ) : null}
          <div className="flex flex-wrap gap-[var(--kern-space-2)]">
            <Button
              size="sm"
              disabled={!canAttach || busy}
              onClick={() => void attach("change")}
            >
              {t("browser.attachChange")}
            </Button>
            {criteria.length > 0 ? (
              <>
                <Select
                  aria-label={t("browser.criterion")}
                  value={criterionId ?? ""}
                  onValueChange={setCriterionId}
                  options={criteria.map((criterion) => ({
                    value: criterion.criterionId,
                    label: criterion.criterionId,
                  }))}
                />
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={!canAttach || busy || criterionId === null}
                  onClick={() => void attach("criterion")}
                >
                  {t("browser.attachReject")}
                </Button>
              </>
            ) : null}
            <Button size="sm" variant="ghost" onClick={() => setPick(null)}>
              {t("browser.discardPick")}
            </Button>
          </div>
          {!canAttach ? (
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("browser.needsDelivery")}
            </p>
          ) : null}
        </section>
      ) : null}
      {errorText !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {errorText}
        </p>
      ) : null}
      {notice !== null ? (
        <p role="status" className="text-[length:var(--kern-font-size-sm)]">
          {notice}
        </p>
      ) : null}
    </div>
  );
}
