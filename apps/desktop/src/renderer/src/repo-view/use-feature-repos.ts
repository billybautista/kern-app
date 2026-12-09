import type { FeatureWorktreeInfo } from "protocol-ts";
import { useEffect, useState } from "react";
import { getKerndClient } from "../kernd-connection";
import { acquireTopic, useWorkspace } from "../kernd-data";

export interface RepoOption {
  id: string;
  name: string;
}

export interface FeatureRepos {
  repos: RepoOption[];
  worktrees: FeatureWorktreeInfo[];
  /** Revision of the delivery being reviewed; null before there is one. */
  deliveryRevision: number | null;
  /** Developer role per repo is resolved by kernd from the repo id. */
  loading: boolean;
}

/**
 * Repos of a feature (with a worktree) or, with no feature, all the repos of
 * the workspace. Follows the feature so a new worktree shows up.
 */
export function useFeatureRepos(
  workspaceId: string | null,
  featureId: string | null,
  /** With no feature: only these repos (the ones of the project). */
  onlyRepoIds: readonly string[] | null = null,
): FeatureRepos {
  const workspace = useWorkspace(workspaceId);
  const [worktrees, setWorktrees] = useState<FeatureWorktreeInfo[]>([]);
  const [deliveryRevision, setDeliveryRevision] = useState<number | null>(null);
  const [loading, setLoading] = useState(featureId !== null);

  useEffect(() => {
    if (featureId === null) {
      setWorktrees([]);
      setDeliveryRevision(null);
      setLoading(false);
      return;
    }
    const client = getKerndClient();
    let stop = false;
    setLoading(true);
    const load = (): void => {
      void client
        .request("feature.get", { featureId })
        .then((feature) => {
          if (stop) {
            return;
          }
          setWorktrees(feature.worktrees);
          setDeliveryRevision(feature.deliveryRevision ?? null);
          setLoading(false);
        })
        .catch(() => {
          if (!stop) {
            setLoading(false);
          }
        });
    };
    load();
    const release = acquireTopic(client, `feature:${featureId}`);
    const off = client.on("feature.updated", (params) => {
      if (params.feature.id === featureId) {
        load();
      }
    });
    return () => {
      stop = true;
      off();
      release();
    };
  }, [featureId]);

  const allRepos = workspace.data?.repositories ?? [];
  const active = worktrees.filter((tree) => tree.state === "active");
  const repos: RepoOption[] =
    featureId === null
      ? allRepos
          .filter(
            (repo) =>
              onlyRepoIds === null ||
              onlyRepoIds.length === 0 ||
              onlyRepoIds.includes(repo.id),
          )
          .map((repo) => ({ id: repo.id, name: repo.name }))
      : active.map((tree) => ({
          id: tree.repoId,
          name:
            allRepos.find((repo) => repo.id === tree.repoId)?.name ??
            tree.repoId,
        }));
  return { repos, worktrees, deliveryRevision, loading };
}
