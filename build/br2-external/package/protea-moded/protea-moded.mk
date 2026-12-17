################################################################################
#
# protea-moded
#
################################################################################

PROTEA_MODED_VERSION = 0.1.0
PROTEA_MODED_SITE = $(BR2_EXTERNAL_PROTEA_PATH)/../../core
PROTEA_MODED_SITE_METHOD = local
PROTEA_MODED_SUBDIR = protea-moded
PROTEA_MODED_CARGO_BUILD_OPTS = --bin protea-moded
PROTEA_MODED_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude target \
	--exclude output \
	--exclude .cache \
	--exclude .git

$(eval $(cargo-package))
