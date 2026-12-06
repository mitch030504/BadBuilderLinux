# Terms

Artifact: downloadable or local exploit/bootstrap/homebrew/update archive (`models::Artifact`).
Install operation: catalog-level copy/write/rename intent (`models::Operation`).
Install plan: fully validated actions prepared before destructive confirmation (`install::InstallPlan`).
Disk identity: hardware fingerprint plus exact device identity (`disks::DiskIdentity`).
Prepared target: disk mounted and leased for copy and later cleanup (`disks::PreparedTarget`).
Bootstrap: payload executed after exploit (`models::Bootstrap`).
