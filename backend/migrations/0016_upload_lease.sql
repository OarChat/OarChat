-- Each successful upload claim gets its own lease id so an expired request
-- cannot complete or release a newer claim for the same ticket.
ALTER TABLE files ADD COLUMN upload_lease uuid;
