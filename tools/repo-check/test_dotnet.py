from planted import ALLOWED, FORBIDDEN, ONE, TWO, PlantedTest

PROJECT = """<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
    <Up>$([MSBuild]::GetDirectoryNameOfFileAbove($(MSBuildThisFileDirectory), root.txt))</Up>
  </PropertyGroup>
  {}
</Project>
"""


class DotnetTests(PlantedTest):
    check_name = "dotnet"

    def setUp(self):
        super().setUp()
        self.write("root.txt", "")
        self.write(f"{TWO}/lib/lib.csproj", PROJECT.format(""))
        self.write(f"{TWO}/lib/Shared.cs", "")
        self.write(f"{TWO}/lib/shared.targets", "<Project />")

    def test_project_reference_in_each_direction(self):
        for source, target in (*FORBIDDEN, *ALLOWED):
            self.write(f"{target}/lib/lib.csproj", PROJECT.format(""))
            name = "-".join(target.split("/"))
            self.write(
                f"{source}/{name}/{name}.csproj",
                PROJECT.format(
                    f'<ItemGroup><ProjectReference Include="$(Up)/{target}/lib/lib.csproj" /></ItemGroup>'
                ),
            )
        errors = self.errors()
        for source, target in FORBIDDEN:
            with self.subTest(source=source, target=target):
                self.assert_refused(
                    errors, source, f"{target}/lib/lib.csproj", "ProjectReference"
                )
        self.assertEqual(len(errors), len(FORBIDDEN))

    def test_indirect_uses(self):
        uses = {
            "Compile": '<Compile Include="$(Up)/apps/two/lib/Shared.cs" Link="Shared.cs" />',
            "None": '<None Include="$(Up)/apps/two/lib/*.targets" />',
            "Reference": '<Reference Include="Lib"><HintPath>$(Up)\\apps\\two\\lib\\Lib.dll</HintPath></Reference>',
        }
        for kind, item in uses.items():
            self.write(
                f"{ONE}/{kind}/a.csproj",
                PROJECT.format(f"<ItemGroup>{item}</ItemGroup>"),
            )
        self.write(
            f"{ONE}/Import/a.csproj",
            PROJECT.format('<Import Project="$(Up)/apps/two/lib/shared.targets" />'),
        )
        errors = self.errors()
        for kind in (*uses, "Import"):
            with self.subTest(kind=kind):
                self.assert_refused(
                    errors, f"{ONE}/{kind}/a.csproj", f"{TWO}/lib/", kind
                )

    def test_project_that_fails_is_reported(self):
        self.write(f"{ONE}/a/a.csproj", "<Project>")
        self.assertIn(f"{ONE}/a/a.csproj: MSBuild failed", "\n".join(self.errors()))
