################################################################################
#
# protea-update
#
################################################################################

PROTEA_UPDATE_VERSION = 0.1.0
PROTEA_UPDATE_SITE = $(BR2_EXTERNAL_PROTEA_PATH)/../../core
PROTEA_UPDATE_SITE_METHOD = local
PROTEA_UPDATE_SUBDIR = protea-update
PROTEA_UPDATE_CARGO_BUILD_OPTS = --bin protea-update
PROTEA_UPDATE_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude target \
	--exclude output \
	--exclude .cache \
	--exclude .git

$(eval $(cargo-package))
