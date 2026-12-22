-- A worker must own a delivery lease before sending. This prevents a slow
-- provider from letting a second worker claim the same job and double-send.
ALTER TABLE mail_outbox ADD COLUMN claim_lease uuid;
