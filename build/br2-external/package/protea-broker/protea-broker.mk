################################################################################
#
# protea-broker
#
################################################################################

PROTEA_BROKER_VERSION = 0.1.0
PROTEA_BROKER_SITE = $(BR2_EXTERNAL_PROTEA_PATH)/../../core
PROTEA_BROKER_SITE_METHOD = local
PROTEA_BROKER_SUBDIR = protea-broker
PROTEA_BROKER_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude target \
	--exclude output \
	--exclude .cache \
	--exclude .git

$(eval $(cargo-package))
