# tenancy_ocid, user_ocid and region are read from ~/.oci/config by `infra up`.
# Override anything here in terraform.tfvars.

variable "oci_profile" {
  description = "Profile name in ~/.oci/config"
  type        = string
  default     = "DEFAULT"
}

variable "tenancy_ocid" {
  type = string
}

variable "user_ocid" {
  description = "Used to create the S3-compatible key for backups"
  type        = string
}

variable "region" {
  description = "Must be your home region: Always Free A1 capacity and IAM keys live there"
  type        = string
}

variable "compartment_ocid" {
  description = "Defaults to the tenancy root compartment"
  type        = string
  default     = ""
}

variable "name" {
  description = "Prefix for every resource; also the VM hostname (letters/digits, max 15 chars)"
  type        = string
  default     = "apps"
}

variable "ssh_public_key_path" {
  description = "Admin public key installed for the ubuntu user"
  type        = string
  default     = "~/.ssh/id_ed25519.pub"
}

# Always Free: 4 OCPU + 24 GB RAM of Ampere A1 in total, 200 GB of block storage in total.
variable "shape" {
  type    = string
  default = "VM.Standard.A1.Flex"
}

variable "ocpus" {
  type    = number
  default = 4
}

variable "memory_gb" {
  type    = number
  default = 24
}

variable "boot_volume_gb" {
  type    = number
  default = 150
}

variable "availability_domain_index" {
  description = "`infra up --retry` rotates this when an AD is out of A1 capacity"
  type        = number
  default     = 0
}

variable "enable_backups" {
  description = "Create an Object Storage bucket + S3 key for nightly Postgres backups (20 GB free)"
  type        = bool
  default     = true
}
