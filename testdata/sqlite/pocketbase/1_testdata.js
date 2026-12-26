// A collection as PocketBase makes them, and the table rowdeo-testkit expects of every database.
migrate((app) => {
  const posts = new Collection({
    type: "base",
    name: "posts",
    fields: [
      { type: "text", name: "title", required: true },
      { type: "number", name: "views" },
      { type: "bool", name: "published" },
      { type: "json", name: "extra" },
    ],
  });
  app.save(posts);
  for (const [title, views] of [["Lasso", 12.5], ["Rodeo", 3]]) {
    const post = new Record(posts);
    post.set("title", title);
    post.set("views", views);
    post.set("published", true);
    post.set("extra", { tags: ["a", "é"] });
    app.save(post);
  }
  app.db().newQuery("CREATE TABLE contract (id INTEGER PRIMARY KEY, name TEXT)").execute();
  const add = (id, name) =>
    app.db().newQuery(`INSERT INTO contract VALUES (${id}, {:name})`).bind({ name }).execute();
  add("1", "Ada");
  add("2", null);
  add("9007199254740993", `<b>é🦀</b> 'q' "d" \\ \` ;--`);
});
