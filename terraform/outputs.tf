output "public_ip" {
  value = oci_core_instance.server.public_ip
}

output "backup_bucket" {
  value = var.enable_backups ? oci_objectstorage_bucket.backups[0].name : ""
}

output "backup_s3_endpoint" {
  value = var.enable_backups ? "https://${data.oci_objectstorage_namespace.ns.namespace}.compat.objectstorage.${var.region}.oraclecloud.com" : ""
}

output "backup_s3_region" {
  value = var.region
}

output "backup_s3_access_key" {
  value = var.enable_backups ? oci_identity_customer_secret_key.backups[0].id : ""
}

output "backup_s3_secret_key" {
  value     = var.enable_backups ? oci_identity_customer_secret_key.backups[0].key : ""
  sensitive = true
}
