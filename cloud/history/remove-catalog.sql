-- Destructive opt-out. Remove the writer before dropping its data.
DROP TRIGGER IF EXISTS record_decision_catalog;
DROP TRIGGER IF EXISTS clear_decision_catalog;
DROP TABLE IF EXISTS decision_catalog;
