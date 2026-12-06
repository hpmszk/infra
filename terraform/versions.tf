terraform {
  required_version = ">= 1.6"

  required_providers {
    oci = {
      source  = "oracle/oci"
      version = ">= 6.0"
    }
  }
}

# Credentials come from ~/.oci/config (create it with `oci setup config`
# or by adding an API key in the OCI console and pasting the snippet).
provider "oci" {
  config_file_profile = var.oci_profile
  region              = var.region
}
