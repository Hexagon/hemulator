// The apps of a server by the group that it puts them in, such as the system of a game
'use strict';

// A list that is no longer is seen at once
const SHORT = 10;

// [name, apps] for each group, sorted by name, or nothing if the list is short or has only one.
// Those without a group come last. An older server tells no groups.
function grouped(apps) {
  const groups = new Map();
  for (const app of apps) {
    const name = app.group || '';
    groups.set(name, [...(groups.get(name) || []), app]);
  }
  if (apps.length <= SHORT || groups.size < 2) return undefined;
  const names = [...groups.keys()].sort((one, other) => (
    !one - !other || one.localeCompare(other, 'en', { numeric: true, sensitivity: 'base' })
  ));
  return names.map((name) => [name || 'Other', groups.get(name)]);
}

// A folder for the system says the same as the heading above it
function short_title({ title, group }) {
  const folder = `${group} / `;
  const is_same = group && title.toLowerCase().startsWith(folder.toLowerCase());
  return is_same ? title.slice(folder.length) : title;
}
