// Gives DuckDB the extensions that are linked with it, before main. The same ones as the feature
// `bundled`: nothing here reads the network or loads another extension.

#include <cstdint>
#include <initializer_list>

struct duckdb_extension_descriptor;
typedef int32_t (*describe)(duckdb_extension_descriptor *);

extern "C" {
int32_t duckdb_register_static_extension(describe);
int32_t duckdb_extension_core_functions_describe(duckdb_extension_descriptor *);
int32_t duckdb_extension_icu_describe(duckdb_extension_descriptor *);
int32_t duckdb_extension_json_describe(duckdb_extension_descriptor *);
int32_t duckdb_extension_parquet_describe(duckdb_extension_descriptor *);
}

// A registration that fails also makes opening a database fail, with the reason.
static const bool registered = [] {
  for (describe each : {duckdb_extension_core_functions_describe, duckdb_extension_icu_describe,
                        duckdb_extension_json_describe, duckdb_extension_parquet_describe}) {
    duckdb_register_static_extension(each);
  }
  return true;
}();
