//! Editor language by file type (FR-001, T029).

use std::path::Path;

use chimp_app::languages::editor_language;

#[test]
fn file_types_map_to_grammars() {
    let cases = [
        ("Program.cs", "csharp"),
        ("app.ts", "typescript"),
        ("App.tsx", "tsx"),
        ("index.js", "javascript"),
        ("lib.mjs", "javascript"),
        ("View.jsx", "javascript"),
        ("package.json", "json"),
        ("tsconfig.JSON", "json"),
        ("Sample.csproj", "html"),
        ("Directory.Build.props", "html"),
        ("web.config", "html"),
        ("data.xml", "html"),
        ("azure-pipelines.yml", "yaml"),
        ("docker-compose.yaml", "yaml"),
        ("README.md", "markdown"),
        ("Cargo.toml", "toml"),
        ("notes.txt", "text"),
        ("Makefile", "text"),
    ];
    for (file, want) in cases {
        assert_eq!(editor_language(Path::new(file)), want, "{file}");
    }
}
