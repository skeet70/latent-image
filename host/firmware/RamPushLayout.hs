-- | The RAM-push layout. The installer section holds for every payload kind:
-- menu/ram_push_installer.c linked at a 32-byte boundary, then its
-- publication table, rendezvous and mailbox. The runtime section is the
-- recipe bank, relocated D3 and Classic Chrome payload.
-- Property publication reserves its carrier-bound table before getter binding;
-- the completed vector supplies a separately validated actual count.
module RamPushLayout
  ( installerInstallOffset
  , installerRollbackOffset
  , installerStatusOffset
  , installerExtent
  , installerHasCallClosure
  , encodePublicationRecord
  , runtimeExecutableBase
  , runtimeDataBase
  , runtimeNameBase
  , runtimeBankEnd
  , runtimeInstallerBase
  , runtimeInstallerExtent
  , runtimeAllocationSize
  , safePublicationOrderFor
  , BankVariant
  , PublicationGroup (..)
  , bankVariant
  , publicationGroups
  , hasPublicationGroup
  , standardBankVariant
  , modalScopedBankVariant
  , lifecycleBankVariant
  , modalLifecycleBankVariant
  , modalEngineBankVariant
  , modalRenderBankVariant
  , modalRenderFrameBankVariant
  , modalValueBankVariant
  , bankVariantTag
  , parseBankVariantTag
  , bankVariantFromIdentity
  , renderHookAddresses
  , renderHookWordFor
  , renderFrameHookAddress
  , renderFrameStockWord
  , renderFrameHookWordFor
  , presenterCallSites
  , PresenterTarget (..)
  , renderFrameRetiredBankAddresses
  , renderFrameRetiredBankIndices
  , renderFrameRetiredClassicChrome
  , legacyPublicationCountFor
  , renderFrameRetiredBodies
  , menuEngineHookAddress
  , menuEngineHookWordFor
  , menuEngineRegionStart
  , menuEngineRegionExtent
  , menuEngineRegionStartFor
  , menuEngineRegionExtentFor
  , publicationCountFor
  , publicationActivationCountFor
  , runtimeInstallerExtentFor
  , runtimeAllocationSizeFor
  , safePublicationOrderForVariant
  , modalHookAddress
  , menuValueHookAddress
  , lifecycleHookAddresses
  , modalHookWordFor
  , captureHookAddress
  , PublicationAddress (..)
  , PublicationIndex (..)
  , publicationSetupCount
  , publicationSetupCountFor
  , publicationActivationCount
  , publicationCount
  , staleFixedReferences
  , PropertyPublicationLayout
  , PublicationCounts
  , propertyPublicationLayout
  , propertyCarrierWordBound
  , propertyPublicationCapacity
  , propertyPublicationCounts
  , publicationActualCount
  , publicationActualSetupCount
  , publicationActualActivationCount
  , propertyInstallerExtent
  , propertyAllocationSize
  , propertyMenuEngineRegionStart
  , propertyMenuEngineRegionExtent
  , propertyPublicationTableOffset
  , propertyPublicationConfigOffset
  , encodePropertyPublicationConfig
  , decodePropertyPublicationConfig
  , validatePropertyPublicationRecords
  , validatePropertyPublicationExtent
  , propertyHookWordFor
  , experimentTask1PumpCallIdentity
  , experimentTask1PumpCallAbiVersion
  , experimentTask1PumpCallSite
  , experimentTask1PumpCallOldWord
  , experimentTask1PumpCallNextWord
  , experimentTask1PumpTarget
  , experimentTask1PumpEntries
  , experimentTask1PumpTableOffset
  , experimentTask1PumpInstallerExtent
  , encodeA32Call
  , decodeA32CallTarget
  ) where

import Control.Monad (when)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (elemIndex, isInfixOf, isSuffixOf, sort)
import Data.Word (Word32)

experimentTask1PumpCallIdentity :: String
experimentTask1PumpCallIdentity = "task1-pump-call-v1"

experimentTask1PumpCallAbiVersion :: Word32
experimentTask1PumpCallAbiVersion = 8

experimentTask1PumpCallSite, experimentTask1PumpCallOldWord, experimentTask1PumpCallNextWord, experimentTask1PumpTarget :: Word32
experimentTask1PumpCallSite = 0x00c23274
experimentTask1PumpCallOldWord = 0xebff62a9
experimentTask1PumpCallNextWord = 0xeaffff41
experimentTask1PumpTarget = 0x00bfbd20

experimentTask1PumpEntries :: Word32 -> (Word32, Word32, Word32)
experimentTask1PumpEntries installer = (installer + 0x5ac, installer + 0x7c0, installer + 0x7ec)

experimentTask1PumpTableOffset, experimentTask1PumpInstallerExtent :: Word32
experimentTask1PumpTableOffset = 0x9d0
experimentTask1PumpInstallerExtent = 0xae0

encodeA32Call :: Word32 -> Word32 -> Either String Word32
encodeA32Call site target
  | displacement `mod` 4 /= 0 = Left "A32 BL target is not word-aligned"
  | displacement < -0x02000000 || displacement > 0x01fffffc = Left "A32 BL target is out of range"
  | otherwise = Right (0xeb000000 .|. fromIntegral ((displacement `div` 4) .&. 0x00ffffff))
 where
  displacement = toInteger target - toInteger site - 8

decodeA32CallTarget :: Word32 -> Word32 -> Maybe Word32
decodeA32CallTarget site word
  | word .&. 0xff000000 /= 0xeb000000 = Nothing
  | otherwise = Just (fromInteger (toInteger site + 8 + signedImmediate * 4))
 where
  immediate = word .&. 0x00ffffff
  signedImmediate =
    if immediate .&. 0x00800000 == 0
      then toInteger immediate
      else toInteger immediate - 0x01000000

-- * Installer

-- | Entry offsets from the installer start.
installerInstallOffset, installerRollbackOffset, installerStatusOffset :: Word32
installerInstallOffset = 0x600
installerRollbackOffset = 0x838
installerStatusOffset = 0x864

-- | The installer's code and read-only data from its start.
installerCodeExtent :: Word32
installerCodeExtent = 0xa84

-- | The installer's extent from its start for a payload of `count`
-- publications: code, the 16-byte publication records, the 128-byte
-- rendezvous and the 104-byte mailbox with its trailing byte, at the
-- alignments of the payload linker scripts.
installerExtent :: Int -> Word32
installerExtent count =
  align32 (align32 (installerCodeExtent + 16 * fromIntegral count) + 128 + 104 + 1)
 where
  align32 offset = (offset + 31) .&. 0xffffffe0

installerHasCallClosure :: String -> Bool
installerHasCallClosure disassembly =
  and
    [ requires "ram_push_install" ["execute_operation", "publish_mailbox"]
    , requires "ram_push_rollback" ["execute_operation", "publish_mailbox"]
    , requires "execute_operation" ["run_rendezvous"]
    , requires "run_rendezvous"
        ["post_peer_park", "wait_for_signal", "ram_push_rendezvous_locked", "publish_words_locked"]
    , ordered "run_rendezvous" ["ram_push_rendezvous_locked", "publish_words_locked"]
    , requires "ram_push_rendezvous_locked" ["validate_old_words", "validate_rollback_words"]
    , requires "publish_words_locked" ["store_new_words", "restore_old_words", "synchronize_current_core"]
    , requires "peer_park_action" ["synchronize_current_core", "ram_push_cpu1_window_exit"]
    , functionPresent "peer_park_complete"
    , contains "post_peer_park" "blx"
    , masked "run_rendezvous"
    , masked "peer_park_action"
    , symbolPresent "ram_push_cpu0_window_exit"
    , symbolPresent "ram_push_cpu1_window_exit"
    ]
 where
  requires name dependencies =
    maybe False
      (\body -> all (\dependency -> ("<" ++ dependency ++ ">") `isInfixOf` body) dependencies)
      (functionBody name)
  ordered name dependencies =
    maybe False (orderedReferences dependencies . lines) (functionBody name)
  orderedReferences [] _ = True
  orderedReferences (dependency : rest) body =
    case dropWhile (not . isInfixOf ("<" ++ dependency ++ ">")) body of
      [] -> False
      _ : after -> orderedReferences rest after
  contains name instruction =
    maybe False (isInfixOf instruction) (functionBody name)
  masked name =
    maybe False
      (\body -> "cpsid" `isInfixOf` body && "cpsie" `isInfixOf` body)
      (functionBody name)
  functionPresent name = maybe False (const True) (functionBody name)
  symbolPresent name = ("<" ++ name ++ ">:") `isInfixOf` disassembly
  functionBody name =
    case dropWhile (not . isSuffixOf ("<" ++ name ++ ">:")) (lines disassembly) of
      [] -> Nothing
      _ : body -> Just (unlines (takeWhile (not . isSuffixOf ">:") body))

encodePublicationRecord :: Word32 -> Word32 -> Word32 -> Word32 -> B.ByteString
encodePublicationRecord address oldWord newWord phase =
  word32 address <> word32 oldWord <> word32 newWord <> word32 phase

-- * Recipe bank and D3 runtime

runtimeExecutableBase :: Word32 -> Word32
runtimeExecutableBase base = base + 0x500

runtimeDataBase :: Word32 -> Word32
runtimeDataBase base = base + 0xa800

runtimeNameBase :: Word32 -> Word32
runtimeNameBase base =
  let minimumName = base + 0xbb00
      candidate = (minimumName .&. 0xffff0000) .|. 0xb784
   in if candidate < minimumName then candidate + 0x10000 else candidate

-- | Exclusive end of writable generated bank data.
runtimeBankEnd :: Word32 -> Word32
runtimeBankEnd base = runtimeNameBase base + 0x400

runtimeInstallerBase :: Word32 -> Word32
runtimeInstallerBase base = (runtimeNameBase base + 0x800 + 31) .&. 0xffffffe0

runtimeInstallerExtent :: Word32
runtimeInstallerExtent = installerExtent publicationCount

runtimeAllocationSize :: Word32
runtimeAllocationSize = 0x1dc98

data PublicationGroup = LifecyclePublications | Modal75Publication | MenuEnginePublication | RenderPublication | MenuValuePublication | RenderFramePublication
  deriving (Eq, Ord, Show)

newtype BankVariant = BankVariant [PublicationGroup]
  deriving (Eq, Show)

-- | Render requires the modal75 and menu-engine groups; render-frame requires render.
bankVariant :: [PublicationGroup] -> Either String BankVariant
bankVariant groups = do
  let ordered = sort groups
      withoutFrame = filter (/= RenderFramePublication) ordered
  when (or (zipWith (==) ordered (drop 1 ordered))) $
    Left "duplicate publication group"
  when (RenderFramePublication `elem` ordered && ordered /= [Modal75Publication, MenuEnginePublication, RenderPublication, RenderFramePublication]) $
    Left "the render-frame group requires exactly modal75, menu-engine and render"
  when (RenderPublication `elem` ordered && withoutFrame /= [Modal75Publication, MenuEnginePublication, RenderPublication]) $
    Left "the render group requires exactly modal75 and menu-engine"
  when (MenuEnginePublication `elem` ordered && filter (\group -> group /= RenderPublication && group /= MenuValuePublication && group /= RenderFramePublication) ordered /= [Modal75Publication, MenuEnginePublication]) $
    Left "the menu-engine group requires exactly the modal75 group"
  when (MenuValuePublication `elem` ordered && ordered /= [Modal75Publication, MenuEnginePublication, MenuValuePublication]) $
    Left "the menu-value group requires exactly the modal75 and menu-engine groups"
  pure (BankVariant ordered)

publicationGroups :: BankVariant -> [PublicationGroup]
publicationGroups (BankVariant groups) = groups

hasPublicationGroup :: PublicationGroup -> BankVariant -> Bool
hasPublicationGroup group = elem group . publicationGroups

standardBankVariant, modalScopedBankVariant, lifecycleBankVariant, modalLifecycleBankVariant, modalEngineBankVariant :: BankVariant
standardBankVariant = BankVariant []
modalScopedBankVariant = BankVariant [Modal75Publication]
lifecycleBankVariant = BankVariant [LifecyclePublications]
modalLifecycleBankVariant = BankVariant [LifecyclePublications, Modal75Publication]
modalEngineBankVariant = BankVariant [Modal75Publication, MenuEnginePublication]

modalRenderBankVariant :: BankVariant
modalRenderBankVariant = BankVariant [Modal75Publication, MenuEnginePublication, RenderPublication]

modalValueBankVariant :: BankVariant
modalValueBankVariant = BankVariant [Modal75Publication, MenuEnginePublication, MenuValuePublication]

-- | The render variant plus the owned VGLIB frame step at `0x006d7920`.
modalRenderFrameBankVariant :: BankVariant
modalRenderFrameBankVariant = BankVariant [Modal75Publication, MenuEnginePublication, RenderPublication, RenderFramePublication]

bankVariantTag :: BankVariant -> String
bankVariantTag variant
  | variant == standardBankVariant = "standard"
  | otherwise = concatTags (map groupTag (publicationGroups variant))
 where
  groupTag LifecyclePublications = "lifecycle"
  groupTag Modal75Publication = "modal75"
  groupTag MenuEnginePublication = "menu-engine"
  groupTag RenderPublication = "render"
  groupTag MenuValuePublication = "menu-value"
  groupTag RenderFramePublication = "render-frame"
  concatTags [] = ""
  concatTags [tag] = tag
  concatTags (tag : rest) = tag ++ "," ++ concatTags rest

parseBankVariantTag :: String -> Either String BankVariant
parseBankVariantTag tag = case filter ((== tag) . bankVariantTag) variants of
  [variant] -> Right variant
  _ -> Left "unknown bank variant tag"
 where
  variants = [standardBankVariant, modalScopedBankVariant, lifecycleBankVariant, modalLifecycleBankVariant, modalEngineBankVariant, modalRenderBankVariant, modalValueBankVariant, modalRenderFrameBankVariant]

-- | Untagged schema-1 packages retain their legacy count identities.
bankVariantFromIdentity :: Maybe String -> Int -> Either String BankVariant
bankVariantFromIdentity tag count = do
  variant <- case tag of
    Just identity -> parseBankVariantTag identity
    Nothing -> case count of
      223 -> Right standardBankVariant
      224 -> Right modalScopedBankVariant
      225 -> Right modalEngineBankVariant
      226 -> Right lifecycleBankVariant
      227 -> Right modalLifecycleBankVariant
      _ -> Left "unsupported legacy bank publication count"
  when (publicationCountFor variant /= count) $
    Left "bank variant tag and publication count disagree"
  pure variant

publicationCountFor :: BankVariant -> Int
publicationCountFor variant = legacyPublicationCountFor variant + sum (map groupCount (publicationGroups variant))
 where
  groupCount LifecyclePublications = 3
  groupCount Modal75Publication = 1
  groupCount MenuEnginePublication = 1
  groupCount RenderPublication = 3
  groupCount MenuValuePublication = 1
  groupCount RenderFramePublication = length presenterCallSites + 1

-- | The bank, Classic Chrome, D3 and capture publications a variant keeps.
legacyPublicationCountFor :: BankVariant -> Int
legacyPublicationCountFor variant = publicationCount - length (retiredLegacyIndicesFor variant)

retiredLegacyIndicesFor :: BankVariant -> [Int]
retiredLegacyIndicesFor variant
  | hasPublicationGroup RenderFramePublication variant =
      renderFrameRetiredBankIndices <> [index | (_, index) <- renderFrameRetiredClassicChrome]
  | otherwise = []

-- | The setup records a variant keeps: the reviewed order's first `legacyPublicationSetupCount` less the retired ones.
publicationSetupCountFor :: BankVariant -> Int
publicationSetupCountFor variant = legacyPublicationSetupCount - length
  [() | PublicationIndex index <- take legacyPublicationSetupCount legacySafePublicationOrder, index `elem` retiredLegacyIndicesFor variant]

publicationActivationCountFor :: BankVariant -> Int
publicationActivationCountFor variant = publicationCountFor variant - publicationSetupCountFor variant

runtimeInstallerExtentFor :: BankVariant -> Word32
runtimeInstallerExtentFor variant
  | variant == standardBankVariant = runtimeInstallerExtent
  | otherwise = installerExtent (publicationCountFor variant)

runtimeAllocationSizeFor :: BankVariant -> Word32
runtimeAllocationSizeFor variant
  | hasPublicationGroup MenuValuePublication variant || hasPublicationGroup RenderFramePublication variant =
      menuEngineRegionStartFor variant 0 + menuEngineRegionExtentFor variant
  | hasPublicationGroup MenuEnginePublication variant =
      menuEngineRegionStart 0 + menuEngineRegionExtent
  | otherwise =
      runtimeAllocationSize + runtimeInstallerExtentFor variant - runtimeInstallerExtent
        + if variant == modalLifecycleBankVariant then 32 else 0

newtype PropertyPublicationLayout = PropertyPublicationLayout BankVariant
  deriving (Eq, Show)

data PublicationCounts = PublicationCounts
  { publicationActualCount :: Int
  , publicationActualSetupCount :: Int
  , publicationActualActivationCount :: Int
  } deriving (Eq, Show)

propertyCarrierWordBound :: Int
propertyCarrierWordBound = 3767

propertyPublicationLayout :: BankVariant -> Either String PropertyPublicationLayout
propertyPublicationLayout variant = do
  when (variant /= modalRenderBankVariant) $
    Left "property publication requires the admitted modal render bank"
  pure (PropertyPublicationLayout variant)

propertyPublicationCapacity :: PropertyPublicationLayout -> Int
propertyPublicationCapacity (PropertyPublicationLayout variant) =
  publicationCountFor variant - 18 + propertyCarrierWordBound

propertyPublicationCounts :: PropertyPublicationLayout -> Int -> Either String PublicationCounts
propertyPublicationCounts (PropertyPublicationLayout variant) delta = do
  when (delta <= 0 || delta > propertyCarrierWordBound) $
    Left "property publication delta leaves the admitted carrier bound"
  let setup = publicationSetupCount - 18 + delta
      activation = publicationActivationCountFor variant
  pure (PublicationCounts (setup + activation) setup activation)

propertyPublicationConfigOffset, propertyPublicationTableOffset :: Word32
propertyPublicationConfigOffset = 0x1ff0
propertyPublicationTableOffset = 0x2000

propertyInstallerExtent :: PropertyPublicationLayout -> Word32
propertyInstallerExtent layout =
  align32 (align32 (propertyPublicationTableOffset + 16 * fromIntegral (propertyPublicationCapacity layout)) + 128 + 104 + 1)
 where
  align32 offset = (offset + 31) .&. 0xffffffe0

propertyMenuEngineRegionStart :: PropertyPublicationLayout -> Word32 -> Either String Word32
propertyMenuEngineRegionStart layout base = do
  _ <- propertyAllocationSize layout base
  pure (base + propertyEngineOffset layout)

propertyEngineOffset :: PropertyPublicationLayout -> Word32
propertyEngineOffset layout =
  (runtimeAllocationSize + propertyInstallerExtent layout - runtimeInstallerExtent + 31) .&. 0xffffffe0

propertyMenuEngineRegionExtent :: PropertyPublicationLayout -> Word32
propertyMenuEngineRegionExtent _ = 0xffc0

propertyAllocationSize :: PropertyPublicationLayout -> Word32 -> Either String Word32
propertyAllocationSize layout base = do
  let size = propertyEngineOffset layout + propertyMenuEngineRegionExtent layout
  when (base .&. 7 /= 0 || toInteger base + toInteger size > toInteger (maxBound :: Word32)) $
    Left "property allocation leaves the aligned address domain"
  pure size

encodePropertyPublicationConfig :: PropertyPublicationLayout -> PublicationCounts -> Either String B.ByteString
encodePropertyPublicationConfig layout counts = do
  expected <- propertyPublicationCounts layout (publicationActualSetupCount counts - publicationSetupCount + 18)
  when (counts /= expected || publicationActualCount counts > propertyPublicationCapacity layout) $
    Left "property publication counts disagree"
  pure (foldMap (word32 . fromIntegral)
    [propertyPublicationCapacity layout, publicationActualCount counts, publicationActualSetupCount counts, publicationActualActivationCount counts])

decodePropertyPublicationConfig :: PropertyPublicationLayout -> B.ByteString -> Either String PublicationCounts
decodePropertyPublicationConfig layout bytes = do
  when (B.length bytes /= 16) $
    Left "property publication config extent differs"
  let wordAt offset = sum
        [fromIntegral (B.index bytes (offset + index)) `shiftL` (8 * index) | index <- [0 .. 3]] :: Word32
      delta = toInteger (wordAt 8) - 113
  when (wordAt 0 /= fromIntegral (propertyPublicationCapacity layout)
      || delta <= 0 || delta > toInteger propertyCarrierWordBound) $
    Left "property publication capacity or setup count differs"
  counts <- propertyPublicationCounts layout (fromInteger delta)
  when (wordAt 4 /= fromIntegral (publicationActualCount counts)
      || wordAt 12 /= fromIntegral (publicationActualActivationCount counts)) $
    Left "property publication actual counts disagree"
  pure counts

propertyHookWordFor :: PropertyPublicationLayout -> Word32 -> PublicationAddress -> Word32 -> Word32 -> Either String Word32
propertyHookWordFor layout base hook target source = do
  size <- propertyAllocationSize layout base
  start <- propertyMenuEngineRegionStart layout base
  expected <- if hook == menuEngineHookAddress then Right 0xe92d4818
    else if hook `elem` renderHookAddresses then Right 0xe92d4ff0
    else Left "property publication hook is not an engine or render entry"
  when (source /= expected || target .&. 3 /= 0 || target < start
      || target - start >= propertyMenuEngineRegionExtent layout) $
    Left "property publication hook source or target differs"
  when (not (toInteger (publicationAddress hook) + 4 <= toInteger base
      || toInteger (publicationAddress hook) >= toInteger base + toInteger size)) $
    Left "property publication hook overlaps the allocation"
  hookBranchWord modalRenderBankVariant base hook target

validatePropertyPublicationExtent :: PropertyPublicationLayout -> Word32 -> Word32 -> Either String ()
validatePropertyPublicationExtent layout start end =
  when (start .&. 3 /= 0 || toInteger end - toInteger start /= 16 * toInteger (propertyPublicationCapacity layout)) $
    Left "property publication table extent differs from its capacity"

validatePropertyPublicationRecords :: PropertyPublicationLayout -> Int -> [Word32] -> Either String PublicationCounts
validatePropertyPublicationRecords layout delta phases = do
  counts <- propertyPublicationCounts layout delta
  when (phases /= replicate (publicationActualSetupCount counts) 0 <> replicate (publicationActualActivationCount counts) 1) $
    Left "property publication count or phases disagree"
  pure counts

newtype PublicationAddress = PublicationAddress { publicationAddress :: Word32 }
  deriving (Eq, Ord, Show)

newtype PublicationIndex = PublicationIndex { publicationIndex :: Int }
  deriving (Eq, Ord, Show)

-- | The capture entry hook appended after every existing logical publication.
captureHookAddress :: PublicationAddress
captureHookAddress = PublicationAddress 0x00e9e038

-- | The reviewed bank, Classic Chrome and D3 order before the capture hook.
legacySafePublicationOrder :: [PublicationIndex]
legacySafePublicationOrder =
  map PublicationIndex $
    [0 .. 35] <> [55 .. 68] <> [88] <> [36 .. 53]
      <> [97 .. 221]
      <> [75,76,72,73,74,69,70,71,77,78,79,80,81,82,83,89,90,91,92,93,94,95,96,84,85,86,87,54]

legacyPublicationSetupCount :: Int
legacyPublicationSetupCount = 131

legacyPublicationCount :: Int
legacyPublicationCount = 222

publicationSetupCount :: Int
publicationSetupCount = legacyPublicationSetupCount

publicationActivationCount :: Int
publicationActivationCount = legacyPublicationCount + 1 - legacyPublicationSetupCount

publicationCount :: Int
publicationCount = legacyPublicationCount + 1

-- | Map the reviewed order onto the actual logical addresses and insert the
-- capture hook after the ready setup records, before prior activations.
safePublicationOrderFor :: [PublicationAddress] -> Either String [PublicationIndex]
safePublicationOrderFor = safeLegacyOrderWithout []

-- | `safePublicationOrderFor` over the reviewed order without the `retired` reviewed indices.
safeLegacyOrderWithout :: [Int] -> [PublicationAddress] -> Either String [PublicationIndex]
safeLegacyOrderWithout retired addresses = do
  let count = publicationCount - length retired
  when (length addresses /= count) $
    Left ("publication count " ++ show (length addresses) ++ ", not " ++ show count)
  let sortedAddresses = sort addresses
  when (or (zipWith (==) sortedAddresses (drop 1 sortedAddresses))) $
    Left "duplicate logical publication address"
  captureIndex <- maybe
    (Left "capture hook publication missing")
    (Right . PublicationIndex)
    (elemIndex captureHookAddress addresses)
  let kept = [PublicationIndex (oldIndex - length (filter (< oldIndex) retired)) | PublicationIndex oldIndex <- legacySafePublicationOrder, oldIndex `notElem` retired]
      keptSetup = legacyPublicationSetupCount - length [() | PublicationIndex oldIndex <- take legacyPublicationSetupCount legacySafePublicationOrder, oldIndex `elem` retired]
      adjust (PublicationIndex oldIndex) =
        PublicationIndex (if oldIndex < publicationIndex captureIndex then oldIndex else oldIndex + 1)
      mappedSetup = map adjust (take keptSetup kept)
      mappedActivation = map adjust (drop keptSetup kept)
      order = mappedSetup ++ [captureIndex] ++ mappedActivation
  when (sort (map publicationIndex order) /= [0 .. count - 1]) $
    Left "derived publication order is not a permutation"
  pure order

modalHookAddress :: PublicationAddress
modalHookAddress = PublicationAddress 0x00bfb028

-- | The engine wrapper `FUN_00bf95c8`.
menuEngineHookAddress :: PublicationAddress
menuEngineHookAddress = PublicationAddress 0x00bf95c8

-- | The IMAGE SIZE dispatcher's jump-table word for property `0xf6`.
menuValueHookAddress :: PublicationAddress
menuValueHookAddress = PublicationAddress 0x00d50084

-- | Tree, picker, and pane entries are the final render publications.
renderHookAddresses :: [PublicationAddress]
renderHookAddresses = map PublicationAddress [0x01164e1c, 0x01163f2c, 0x011662a0]

-- | VGLIB's frame step `FUN_006d7920`, the render-frame group's final publication.
renderFrameHookAddress :: PublicationAddress
renderFrameHookAddress = PublicationAddress 0x006d7920

-- | `push {r4-r8,r11,lr}` at `0x006d7920`.
renderFrameStockWord :: Word32
renderFrameStockWord = 0xe92d49f0

-- | The owned presenter a retargeted call site reaches.
data PresenterTarget = BankPresent | RenderPresentD40094
  deriving (Eq, Show)

-- | The image-5 `bl` sites that pass event `0x816` to the presenter `0x00d3d894`, its forwarder `0x00d40760`
-- (`0x00c2eba0`) or `0x00d40094`, with their stock words. The render-frame group retargets them after the
-- render hooks, so `0x00d3d894` stays a retained service for every other event.
presenterCallSites :: [(PublicationAddress, Word32, PresenterTarget)]
presenterCallSites =
  [ (PublicationAddress address, word, target)
  | (address, word, target) <-
      [ (0x00c32404, 0xeb042d22, BankPresent), (0x00ca02c0, 0xeb027573, BankPresent), (0x00ca030c, 0xeb027560, BankPresent)
      , (0x00ca4824, 0xeb02641a, BankPresent), (0x00ca5070, 0xeb026207, BankPresent), (0x00cc464c, 0xeb01e490, BankPresent)
      , (0x00d152a4, 0xeb00a17a, BankPresent), (0x00d449ac, 0xebffe3b8, BankPresent), (0x00d44d24, 0xebffe2da, BankPresent)
      , (0x00c2eba0, 0xeb0446ee, BankPresent)
      , (0x00c2da10, 0xeb04499f, RenderPresentD40094), (0x00c2eb6c, 0xeb044548, RenderPresentD40094)
      , (0x00c2f368, 0xeb044349, RenderPresentD40094), (0x00c2f39c, 0xeb04433c, RenderPresentD40094)
      , (0x00c32298, 0xeb04377d, RenderPresentD40094), (0x00c32360, 0xeb04374b, RenderPresentD40094) ] ]

-- | The bank publications the render-frame variant drops: the label-id gate at `0x011640f0` inside the retired
-- picker body, the presenter entry branch and the two current-value calls inside the retired pane body.
renderFrameRetiredBankAddresses :: [PublicationAddress]
renderFrameRetiredBankAddresses = map PublicationAddress [0x011640f0, 0x00d3d894, 0x0116657c, 0x011675c4]

-- | `renderFrameRetiredBankAddresses`' reviewed indices: the bank's 97 sorted by activation priority, then address.
renderFrameRetiredBankIndices :: [Int]
renderFrameRetiredBankIndices = [7, 91, 95, 96]

-- | The Classic Chrome publication the render-frame variant drops, with its legacy logical index: the label-id gate
-- at `0x01164308` inside the retired picker body.
renderFrameRetiredClassicChrome :: [(PublicationAddress, Int)]
renderFrameRetiredClassicChrome = [(PublicationAddress 0x01164308, 146)]

-- | The stock bodies the render-frame unit takes over, each without its published entry word: frame step, menu
-- dispatch, draw root, picker, tree and pane. No core may fetch them while the package is installed. The modal
-- dispatcher body `[0x00bfb02c,0x00bfb124)` is absent: the modal trace guards each of its instructions and counts
-- their fetches itself.
renderFrameRetiredBodies :: [(Word32, Word32)]
renderFrameRetiredBodies =
  [ (0x006d7924, 0x006d7e00), (0x00bf95cc, 0x00bf95f4), (0x01158160, 0x01158188)
  , (0x01163f30, 0x01164e1c), (0x01164e20, 0x01165aa0), (0x011662a4, 0x011675ec) ]

-- | The owned engine's code and tree, placed after the scoped modal
-- allocation's end.
menuEngineRegionStart :: Word32 -> Word32
menuEngineRegionStart base = base + ((runtimeAllocationSizeFor modalScopedBankVariant + 31) .&. 0xffffffe0)

menuEngineRegionExtent :: Word32
menuEngineRegionExtent = 0x20040

menuEngineRegionStartFor :: BankVariant -> Word32 -> Word32
menuEngineRegionStartFor variant base
  | hasPublicationGroup MenuValuePublication variant = base + 0x1dd00
  | hasPublicationGroup RenderPublication variant =
      base + ((runtimeAllocationSize + runtimeInstallerExtentFor variant - runtimeInstallerExtent + 31) .&. 0xffffffe0)
  | otherwise = menuEngineRegionStart base

menuEngineRegionExtentFor :: BankVariant -> Word32
menuEngineRegionExtentFor variant
  | hasPublicationGroup MenuValuePublication variant = 0x20000
  -- The render region plus 0x30000 bytes for the frame step and the render, core, libm and builtins code it places here.
  | hasPublicationGroup RenderFramePublication variant = 0x50000
  | otherwise = menuEngineRegionStart 0 + menuEngineRegionExtent - menuEngineRegionStartFor variant 0

lifecycleHookAddresses :: [PublicationAddress]
lifecycleHookAddresses = map PublicationAddress [0x00e99e8c, 0x00e6a754, 0x00e6bb90]

safePublicationOrderForVariant :: BankVariant -> [PublicationAddress] -> Either String [PublicationIndex]
safePublicationOrderForVariant variant addresses = do
  when (length addresses /= publicationCountFor variant) $
    Left "selected publication count differs"
  let sortedAddresses = sort addresses
  when (or (zipWith (==) sortedAddresses (drop 1 sortedAddresses))) $
    Left "duplicate logical publication address"
  let modalSelected = hasPublicationGroup Modal75Publication variant
      engineSelected = hasPublicationGroup MenuEnginePublication variant
      valueSelected = hasPublicationGroup MenuValuePublication variant
      frameSelected = hasPublicationGroup RenderFramePublication variant
      finalHooks = [modalHookAddress | modalSelected] <> [menuEngineHookAddress | engineSelected]
        <> [menuValueHookAddress | valueSelected]
        <> [hook | hasPublicationGroup RenderPublication variant, hook <- renderHookAddresses]
        <> [site | frameSelected, (site, _, _) <- presenterCallSites] <> [renderFrameHookAddress | frameSelected]
  when (not (null finalHooks) && drop (length addresses - length finalHooks) addresses /= finalHooks) $
    Left "scoped modal hook must occur once at the final logical index"
  when (not modalSelected && modalHookAddress `elem` addresses) $
    Left "modal hook present without its publication group"
  when (not engineSelected && menuEngineHookAddress `elem` addresses) $
    Left "menu engine hook present without its publication group"
  when (not valueSelected && menuValueHookAddress `elem` addresses) $
    Left "menu value hook present without its publication group"
  when (not frameSelected && renderFrameHookAddress `elem` addresses) $
    Left "render frame hook present without its publication group"
  when (not frameSelected && any (\(site, _, _) -> site `elem` addresses) presenterCallSites) $
    Left "presenter call site present without the render-frame group"
  when (any (`elem` addresses) [address | frameSelected, address <- renderFrameRetiredBankAddresses <> map fst renderFrameRetiredClassicChrome]) $
    Left "render-frame variant keeps a retired publication"
  let lifecycleAddresses = if hasPublicationGroup LifecyclePublications variant then lifecycleHookAddresses else []
      selectedAddresses = lifecycleAddresses <> finalHooks
      legacyCount = legacyPublicationCountFor variant
  when (drop legacyCount addresses /= selectedAddresses) $
    Left "publication group destinations or logical order differ"
  order <- safeLegacyOrderWithout (retiredLegacyIndicesFor variant) (take legacyCount addresses)
  pure (order <> map PublicationIndex [legacyCount .. publicationCountFor variant - 1])

modalHookWordFor :: BankVariant -> Word32 -> Word32 -> Word32 -> Either String Word32
modalHookWordFor variant base target source = do
  when (not (hasPublicationGroup Modal75Publication variant)) $
    Left "modal hook requires the modal75 publication group"
  when (source /= 0xe92d4ff0) $
    Left "stock modal entry is not push r4-r11,lr"
  when (target .&. 3 /= 0 || target < runtimeExecutableBase base || target >= runtimeDataBase base) $
    Left "modal target leaves bank executable storage"
  hookBranchWord variant base modalHookAddress target

-- | The branch at `0xbf95c8` to the owned engine entry in the engine region.
menuEngineHookWordFor :: BankVariant -> Word32 -> Word32 -> Word32 -> Either String Word32
menuEngineHookWordFor variant base target source = do
  when (not (hasPublicationGroup MenuEnginePublication variant)) $
    Left "menu engine hook requires the menu-engine publication group"
  when (source /= 0xe92d4818) $
    Left "stock engine wrapper entry is not push r3,r4,r11,lr"
  when (target .&. 3 /= 0 || target < menuEngineRegionStartFor variant base || target >= menuEngineRegionStartFor variant base + menuEngineRegionExtentFor variant) $
    Left "menu engine target leaves the engine region"
  hookBranchWord variant base menuEngineHookAddress target

renderHookWordFor :: BankVariant -> Word32 -> PublicationAddress -> Word32 -> Word32 -> Either String Word32
renderHookWordFor variant base hook target source = do
  when (not (hasPublicationGroup RenderPublication variant) || hook `notElem` renderHookAddresses) $
    Left "render hook requires the render publication group and a render entry"
  when (source /= 0xe92d4ff0) $
    Left "stock render entry is not push r4-r11,lr"
  when (target .&. 3 /= 0 || target < menuEngineRegionStartFor variant base || target >= menuEngineRegionStartFor variant base + menuEngineRegionExtentFor variant) $
    Left "render target leaves the engine region"
  hookBranchWord variant base hook target

-- | The branch at `0x006d7920` to `rb_render_frame_entry` in the engine region.
renderFrameHookWordFor :: BankVariant -> Word32 -> Word32 -> Word32 -> Either String Word32
renderFrameHookWordFor variant base target source = do
  when (not (hasPublicationGroup RenderFramePublication variant)) $
    Left "render frame hook requires the render-frame publication group"
  when (source /= renderFrameStockWord) $
    Left "stock frame step entry is not push r4-r8,r11,lr"
  when (target .&. 3 /= 0 || target < menuEngineRegionStartFor variant base || target >= menuEngineRegionStartFor variant base + menuEngineRegionExtentFor variant) $
    Left "render frame target leaves the engine region"
  hookBranchWord variant base renderFrameHookAddress target

hookBranchWord :: BankVariant -> Word32 -> PublicationAddress -> Word32 -> Either String Word32
hookBranchWord variant base (PublicationAddress hook) target = do
  when (base .&. 7 /= 0 || base > maxBound - runtimeAllocationSizeFor variant) $
    Left "scoped allocation leaves the aligned address domain"
  let allocationEnd = toInteger base + toInteger (runtimeAllocationSizeFor variant)
      delta = toInteger target - toInteger hook - 8
  when (not (toInteger hook + 4 <= toInteger base || toInteger hook >= allocationEnd)) $
    Left "hook overlaps the allocation"
  when (delta `mod` 4 /= 0 || delta < -0x2000000 || delta > 0x1fffffc) $
    Left "hook leaves the A32 branch domain"
  pure (0xea000000 .|. (fromInteger (delta `div` 4) .&. 0x00ffffff))

staleFixedReferences :: Word32 -> Word32 -> B.ByteString -> [(Int, Word32)]
staleFixedReferences low high bytes = direct <> movPairs
 where
  -- Literal-pool and data pointers are word-aligned; unaligned windows are code or constant bytes.
  direct =
    [ (offset, value)
    | offset <- [0, 4 .. B.length bytes - 4]
    , let value = wordAt offset
    , low <= value
    , value < high
    ]
  movPairs =
    [ (offset, value)
    | offset <- [0, 4 .. B.length bytes - 8]
    , let lower = wordAt offset
    , isMovw lower
    , upperOffset <- [offset + 4, offset + 8 .. min (offset + 32) (B.length bytes - 4)]
    , let upper = wordAt upperOffset
    , isMovt upper
    , register lower == register upper
    , let value = (immediate upper `shiftL` 16) .|. immediate lower
    , low <= value
    , value < high
    ]
  wordAt offset =
    sum
      [fromIntegral (B.index bytes (offset + index)) `shiftL` (8 * index) | index <- [0 .. 3]]
  isMovw word = word .&. 0x0ff00000 == 0x03000000
  isMovt word = word .&. 0x0ff00000 == 0x03400000
  register word = (word `shiftR` 12) .&. 15
  immediate word = ((word `shiftR` 16) .&. 15) `shiftL` 12 .|. (word .&. 0xfff)

word32 :: Word32 -> B.ByteString
word32 word = B.pack [fromIntegral ((word `div` (256 ^ index)) `mod` 256) | index <- [0 .. 3 :: Int]]
