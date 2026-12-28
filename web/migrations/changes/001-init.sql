--liquibase formatted sql

--changeset bendoepker:001

CREATE TABLE users (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    name            VARCHAR NOT NULL,
    email           VARCHAR NOT NULL UNIQUE,
    password_hash   VARCHAR NOT NULL
);

CREATE TABLE sites (
    id              INT PRIMARY KEY,
    name            VARCHAR NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL,
    created_by_id   UUID NOT NULL
                    CONSTRAINT fk_createdbyid_users_id REFERENCES users(id),
    modified_at     TIMESTAMPTZ NOT NULL,
    modified_by_id  UUID NOT NULL
                    CONSTRAINT fk_modifiedbyid_users_id REFERENCES users(id)
);

CREATE TABLE user_connections (
    user_id         UUID NOT NULL
                    CONSTRAINT fk_userid_users_id REFERENCES users(id),
    site_id         INT NOT NULL
                    CONSTRAINT fk_siteid_sites_id REFERENCES sites(id),
    established_at  TIMESTAMPTZ NOT NULL,
    last_seen_at    TIMESTAMPTZ NOT NULL,
    disconnected_at TIMESTAMPTZ,
    PRIMARY KEY (user_id, site_id)
);

--rollback DROP TABLE user_connections;
--rollback DROP TABLE sites;
--rollback DROP TABLE users;
