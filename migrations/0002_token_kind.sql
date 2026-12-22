-- How the token is delivered: as a plain link, or hidden in a Word document.
ALTER TABLE tokens ADD COLUMN kind TEXT NOT NULL DEFAULT 'url' CHECK (kind IN ('url', 'docx'));
