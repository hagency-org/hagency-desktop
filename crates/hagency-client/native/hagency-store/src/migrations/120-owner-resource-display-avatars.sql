-- The face a resource's coding agent wears on this computer, saved with its
-- local display name: a short key the app chooses, such as "fox". Like the
-- name, it is profile-local display metadata and never part of effective
-- resource, provider, seat, grant, contribution, or execution authority.
CREATE TABLE owner_resource_display_avatars (
    profile TEXT NOT NULL CHECK(length(profile)=64),
    resource_id TEXT NOT NULL REFERENCES resources(id),
    avatar TEXT NOT NULL CHECK(length(avatar) BETWEEN 1 AND 32 AND avatar NOT GLOB '*[^a-z0-9-]*'),
    PRIMARY KEY(profile,resource_id)
);
