################################################################################
#
# protea-authd
#
################################################################################

PROTEA_AUTHD_VERSION = 0.1.0
PROTEA_AUTHD_SITE = $(BR2_EXTERNAL_PROTEA_PATH)/../../core
PROTEA_AUTHD_SITE_METHOD = local
PROTEA_AUTHD_SUBDIR = protea-auth
PROTEA_AUTHD_CARGO_BUILD_OPTS = --bin protea-authd
PROTEA_AUTHD_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude target \
	--exclude output \
	--exclude .cache \
	--exclude .git

$(eval $(cargo-package))
