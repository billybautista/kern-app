-- Preserve the PR membership of each reviewable delivery.
CREATE TABLE feature_delivery_revision_prs (
    feature_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    repo_id TEXT NOT NULL,
    pr_number INTEGER NOT NULL,
    PRIMARY KEY (feature_id, revision, repo_id, pr_number),
    FOREIGN KEY (feature_id, revision)
        REFERENCES feature_delivery_revisions (feature_id, revision) ON DELETE CASCADE
);

-- Notice application records the exact PRs that were presented for manual verification.
INSERT INTO feature_delivery_revision_prs (feature_id, revision, repo_id, pr_number)
SELECT pr.feature_id, pr.revision, pr.repo_id, pr.pr_number
FROM feature_pr_reconciliations pr
JOIN feature_delivery_revisions r USING (feature_id, revision)
WHERE pr.action = 'apply_notice';

-- Deliveries without a checklist have only their original scoped PR checkpoint.
INSERT OR IGNORE INTO feature_delivery_revision_prs (feature_id, revision, repo_id, pr_number)
SELECT r.feature_id, r.revision, d.repo_id, d.pr_number
FROM feature_delivery_revisions r
JOIN feature_deliveries d ON d.feature_id = r.feature_id
WHERE d.pr_number IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM feature_pr_reconciliations pr
                  WHERE pr.feature_id = r.feature_id AND pr.revision = r.revision
                    AND pr.action = 'apply_notice')
  AND ((r.revision = 1 AND d.step_key LIKE '%/%' AND d.step_key NOT LIKE '%/%/%')
       OR d.step_key LIKE '%/delivery:' || r.revision
       OR d.step_key LIKE '%/delivery:' || r.revision || ':%');

-- An interrupted confirmation from the previous daemon could include historical PRs.
DELETE FROM feature_pr_reconciliations
WHERE action = 'clear_notice' AND status = 'pending'
  AND NOT EXISTS (SELECT 1 FROM feature_delivery_revision_prs pr
                  WHERE pr.feature_id = feature_pr_reconciliations.feature_id
                    AND pr.revision = feature_pr_reconciliations.revision
                    AND pr.repo_id = feature_pr_reconciliations.repo_id
                    AND pr.pr_number = feature_pr_reconciliations.pr_number);

CREATE TABLE feature_delivery_reopens (
    feature_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    prepared INTEGER NOT NULL DEFAULT 0 CHECK (prepared IN (0, 1)),
    PRIMARY KEY (feature_id, revision),
    FOREIGN KEY (feature_id, revision)
        REFERENCES feature_delivery_revisions (feature_id, revision) ON DELETE CASCADE
);
