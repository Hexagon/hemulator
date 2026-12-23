import lume from "lume/mod.ts";
import lumocs from "lumocs/mod.ts";

const site = lume({
  src: "src",
  location: new URL("https://hemulator.56k.guru"),
});

site.use(lumocs());
site.copy("img");

// Metadata for search engines and link previews. `title` is the short name used
// in the menu; `seo_title` and `description` are set per page.
site.data("metas", {
  site: "Hemulator",
  lang: "en",
  title: (data: Lume.Data) => data.seo_title ?? data.title,
  description: "=description",
  image: "/img/social-card.png",
  generator: true,
});

export default site;
