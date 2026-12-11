{-# LANGUAGE OverloadedStrings #-}
-- | C1's declared body-state scenario: the state body B is in when C1 boots, as emulator inputs only (run-document
-- device state, NAND image, card image), with each element's source. Stock makes the settings and backup state: its
-- first start on the adjustment NAND with a language and a date entered on its own screens, then POWER OFF, exported
-- by the RAM-push bridge's @nand-export@ and @backup-export@.
--
-- Stock 1.50 reads the backup device (the companion on @serial_spi1@, transmit port @0xfff8405c@) through field
-- table @0x7c9b54@: header byte i is register @0x50 + i@ (key table @0x7cb7d4@), the clock counter is registers
-- @0x41..0x44@, and @0x60@ is the boot status. @power_profiles_startup@ @0x6a75a4@ accepts the header only when byte
-- 14 is @0xaa@ and the 16 bytes sum to 0 mod 256; otherwise it installs defaults (@0x7cb7f4@).
-- @calendar_validate_fields@ @0x6b10c4@ replaces a counter whose year exceeds 50 with 2000-01-01 and rewrites it.
-- Header byte 11 bit 0 is the date-set flag: the current-profile record at @0x0096cc64@ carries the header, and
-- setting 2's getter (@0x61e110@ case 2, @0x6242dc@) returns bit 0 of its byte 11, which gates machine 76's
-- date-not-set prompt.
module Emulation.BodyScenario
  ( Provenance (..)
  , Element (..)
  , Backup (..)
  , parseBackup
  , backupHeader
  , bodyBHeader
  , bodyBBootStatus
  , HeaderSource (..)
  , scenarioHeader
  , scenarioElements
  , withBackup
  , carriedRunDocument
  , carriedWithBootStatus
  , c1BodyRunDocument
  , CardGeometry (..)
  , withCard
  , headerValid
  , dateSet
  , clockYear
  ) where

import Data.Aeson (Value (..))
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (testBit)
import Data.List (sort)
import Data.Scientific (toBoundedInteger)
import qualified Data.Vector as V
import Data.Word (Word8)
import Emulation.LensDetect (lensDetectDeasserted)

-- | Where a scenario element's value comes from.
data Provenance
  = BodyRead String
  -- ^ read from body B; the evidence record
  | EmulatorDerived String
  -- ^ produced by stock in the emulator from declared inputs; how
  | Assumption String
  -- ^ no body read; why this value
  | Identity String
  -- ^ the same bytes the camera session uses; which input
  deriving (Eq, Show)

data Element = Element
  { elementName :: String
  , elementValue :: String
  , elementProvenance :: Provenance
  } deriving (Eq, Show)

-- | The backup companion as the bridge's @backup-export@ left it: every register and the clock counter.
data Backup = Backup
  { backupRegisters :: [(Int, Word8)]
  , backupSeconds :: Integer
  } deriving (Eq, Show)

parseBackup :: Value -> Either String Backup
parseBackup (Object export) = do
  registers <- case KM.lookup "registers" export of
    Just (Array items) -> traverse pair (V.toList items)
    _ -> Left "backup export lacks registers"
  seconds <- case KM.lookup "clock" export of
    Just (Object clock) | Just (Number value) <- KM.lookup "seconds" clock, Just whole <- toBoundedInteger value ->
      Right (toInteger (whole :: Int))
    _ -> Left "backup export lacks clock seconds"
  Right (Backup registers seconds)
  where
    pair (Array entry) | [Number address, Number value] <- V.toList entry
                       , Just a <- toBoundedInteger address, Just v <- toBoundedInteger value, a < 128 = Right (a, v)
    pair _ = Left "backup export registers must be [address, byte] pairs"
parseBackup _ = Left "backup export is not an object"

backupHeader :: Backup -> [Word8]
backupHeader backup = [value | address <- [0x50 .. 0x5f], (a, value) <- backupRegisters backup, a == address]

-- | Body B's backup-device header as stock's boot copy at @0x400a00d0@ held it in an ordinary cardless boot after a
-- power-switch off (E-BODY-B-FIDELITY-BOOT-INPUTS-150). Stale: its file and folder counters (bytes 0..3) have moved
-- with the shots taken since; the LW1 re-run's header windows replace it.
bodyBHeader :: [Word8]
bodyBHeader = [0xa4, 0x17, 0x74, 0x00, 0xd0, 0x07, 0x01, 0xff, 0x00, 0x80, 0x01, 0x07, 0x00, 0x00, 0xaa, 0xc8]

-- | Which header the scenario's backup carries: body B's read (the scenario), or the one stock wrote in the make run
-- (the control).
data HeaderSource = BodyBHeader | StockMadeHeader
  deriving (Eq, Show)

-- | The exported backup with its header registers (@0x50..0x5f@) from the chosen source.
scenarioHeader :: HeaderSource -> Backup -> Backup
scenarioHeader StockMadeHeader backup = backup
scenarioHeader BodyBHeader backup =
  backup {backupRegisters = [(a, if a >= 0x50 && a <= 0x5f then bodyBHeader !! (a - 0x50) else v) | (a, v) <- backupRegisters backup]}

-- | The companion boot status the same boot read at @0x400a00c0@: @0x12@ after an ordinary power-off.
bodyBBootStatus :: Word8
bodyBBootStatus = 0x12

headerValid :: [Word8] -> Bool
headerValid header = length header == 16 && header !! 14 == 0xaa && sum (map fromIntegral header :: [Int]) `mod` 256 == 0

dateSet :: [Word8] -> Bool
dateSet header = length header == 16 && testBit (header !! 11) 0

-- | Years since 2000 of a clock counter in seconds, with stock's four-year cycle of 1461 days (table @0x7c9c28@).
clockYear :: Integer -> Integer
clockYear seconds = let days = seconds `div` 86400 in 4 * (days `div` 1461) + min 3 (yearInCycle (days `mod` 1461))
  where
    yearInCycle day | day < 366 = 0 | otherwise = 1 + (day - 366) `div` 365

-- | Elements of the scenario whose backup carries @header@'s header and whose card is @card@ (what the image is and
-- where it comes from); @made@ is the make run's export.
scenarioElements :: HeaderSource -> (String, Provenance) -> Backup -> [Element]
scenarioElements header (cardValue, cardSource) made =
  [ Element "settings NAND" "stock 1.50 first start on the stored-f7=1 adjustment NAND, committed at POWER OFF (nand-export)"
      (EmulatorDerived "stock writes its own settings; body B's settings area was not imaged, so values other than language and date are stock's first-start defaults")
  , Element "language" "ENGLISH, picked on stock's START MENU (Up x12 from 日本語, OK)"
      (Assumption "body B's language setting is unread")
  , case header of
      BodyBHeader -> Element "backup header (companion 0x50..0x5f)" (hexBytes bodyBHeader)
        (BodyRead "E-BODY-B-FIDELITY-BOOT-INPUTS-150 (0x400a00d0, ordinary cardless boot, 2026-12-05); stale: the counters (bytes 0..3) moved with shots to 2026-12-08, refreshed from the LW1 re-run's header windows")
      StockMadeHeader -> Element "backup header (companion 0x50..0x5f), control" (hexBytes (backupHeader made))
        (EmulatorDerived "stock's own header writes through first start, the date entry and POWER OFF (backup-export)")
  , Element "control header (stock-made)" (hexBytes (backupHeader made))
      (EmulatorDerived "the make run's backup-export; boot it with --control-header to compare against body B's")
  , Element "date-set flag (header byte 11 bit 0; profile setting 2, 0x0096cc6f bit 0)" (if dateSet chosen then "set" else "clear")
      (if header == BodyBHeader then BodyRead "byte 11 = 0x07 in E-BODY-B-FIDELITY-BOOT-INPUTS-150" else EmulatorDerived "stock sets it when its date screen is answered")
  , Element "clock counter (companion 0x41..0x44)" (show (backupSeconds made) ++ " s from 2000-01-01, year " ++ show (2000 + clockYear (backupSeconds made)) ++ ", advancing at the run document's tick rate")
      (EmulatorDerived "2026-12-09 00:00 entered on stock's date screen, counted by the companion clock to POWER OFF; body B's counter is unread")
  , Element "companion boot status (0x60)" (hexBytes [bodyBBootStatus])
      (BodyRead "E-BODY-B-FIDELITY-BOOT-INPUTS-150 (0x400a00c0); 0x12 follows an ordinary power-off (E-BOOT-REASON-CORRELATION-150)")
  , Element "lens detect (GPIO port 0 bit 4)" "deasserted (port-0 input 0xe7c)"
      (Assumption "the C1 run condition is no lens mounted; LW1 read 0x009504d4 = 0 once with no lens, and the line's level with no lens is unread (widened LW1 reads 0x00828230)")
  , Element "SD card" cardValue cardSource
  ]
  where
    chosen = backupHeader (scenarioHeader header made)
    hexBytes = unwords . map hexByte
    hexByte byte = let (high, low) = byte `divMod` 16 in [digit high, digit low]
    digit value = "0123456789abcdef" !! fromIntegral value

-- | The run document with @serial_spi1@'s clocked register endpoint holding the backup: every register the export
-- carries, boot status @0x60@ replaced, and the clock started at the exported counter. Refuses a backup whose
-- register set differs from the endpoint's, an invalid header, or a counter @calendar_validate_fields@ would reset.
withBackup :: Backup -> Word8 -> Value -> Either String Value
withBackup backup status document
  | not (headerValid (backupHeader backup)) = Left "backup header must be 16 bytes with byte 14 0xaa and a zero sum"
  | clockYear (backupSeconds backup) > 50 = Left "backup clock counter is past year 50"
  | otherwise = placeBackup [(a, if a == 0x60 then status else v) | (a, v) <- backupRegisters backup] (backupSeconds backup) document

-- | A continuation's run document: DOCUMENT (the session's own) with the companion exactly as the session's
-- @backup-export@ left it, every register including boot status @0x60@ and the clock from the exported counter. It
-- admits any header and counter, since judging them is stock's job at the next boot.
carriedRunDocument :: Backup -> Value -> Either String Value
carriedRunDocument backup = placeBackup (backupRegisters backup) (backupSeconds backup)

-- | A continuation after an orderly POWER OFF: 'carriedRunDocument' with boot status @0x60@ at STATUS, the value the
-- next switch-on boot reads (body B read 'bodyBBootStatus' after an ordinary power-off); the export, taken in the
-- power-off terminal, still holds the value the power-off left there.
carriedWithBootStatus :: Word8 -> Backup -> Value -> Either String Value
carriedWithBootStatus status backup =
  placeBackup [(a, if a == 0x60 then status else v) | (a, v) <- backupRegisters backup] (backupSeconds backup)

placeBackup :: [(Int, Word8)] -> Integer -> Value -> Either String Value
placeBackup exported seconds document = editNode document
  where
    editNode (Object fields) = do
      devices <- objectField "devices" fields
      nodes <- arrayField "nodes" devices
      let matches = [index | (index, Object node) <- zip [0 ..] (V.toList nodes), KM.lookup "name" node == Just (String "serial_spi1")]
      index <- case matches of
        [single] -> Right single
        _ -> Left "run document needs exactly one serial_spi1 node"
      node <- asObject (nodes V.! index)
      model <- objectField "model" node
      routes <- arrayField "routes" model
      let clocked = [i | (i, Object route) <- zip [0 ..] (V.toList routes), clockOf route /= Nothing]
      routeIndex <- case clocked of
        [single] -> Right single
        _ -> Left "serial_spi1 needs exactly one register endpoint with a clock"
      route <- asObject (routes V.! routeIndex)
      endpoint <- objectField "endpoint" route
      options <- objectField "options" endpoint
      clock <- objectField "clock" options
      registers <- arrayField "registers" options
      let declared = [address | Array entry <- V.toList registers, Just (Number a) <- [entry V.!? 0], Just address <- [toBoundedInteger a :: Maybe Int]]
      if sort declared == sort (map fst exported) then Right () else Left "backup registers differ from serial_spi1's declared registers"
      let registers' = Array (V.fromList [Array (V.fromList [Number (fromIntegral a), Number (fromIntegral v)]) | (a, v) <- exported])
          clock' = KM.insert "initial_seconds" (Number (fromInteger seconds)) clock
          options' = KM.insert "clock" (Object clock') (KM.insert "registers" registers' options)
          route' = KM.insert "endpoint" (Object (KM.insert "options" (Object options') endpoint)) route
          model' = KM.insert "routes" (Array (routes V.// [(routeIndex, Object route')])) model
          node' = KM.insert "model" (Object model') node
          devices' = KM.insert "nodes" (Array (nodes V.// [(index, Object node')])) devices
      Right (Object (KM.insert "devices" (Object devices') fields))
    editNode _ = Left "run document is not an object"
    clockOf route = case KM.lookup "endpoint" route of
      Just (Object endpoint) | Just (Object options) <- KM.lookup "options" endpoint, Just (Object clock) <- KM.lookup "clock" options -> Just clock
      _ -> Nothing
    asObject (Object value) = Right value
    asObject _ = Left "run document entry is not an object"
    objectField key value = maybe (Left ("run document lacks " ++ show key)) asObject (KM.lookup key value)
    arrayField key value = case KM.lookup key value of
      Just (Array items) -> Right items
      _ -> Left ("run document lacks array " ++ show key)

-- | C1's scenario run document: lens detect deasserted, the stock-made backup with @header@'s header, and body B's
-- boot status.
c1BodyRunDocument :: HeaderSource -> Backup -> Value -> Either String Value
c1BodyRunDocument header backup document = lensDetectDeasserted document >>= withBackup (scenarioHeader header backup) bodyBBootStatus

-- | A card image as the RAM-push bridge loads it: its whole-card sectors and how many hold a nonzero byte.
data CardGeometry = CardGeometry
  { cardSectors :: Integer
  , cardNonzeroSectors :: Integer
  } deriving (Eq, Show)

-- | The run document with SD host @sd@ declaring the card: the image's sectors as the card's capacity, which FujiMod's
-- SDHC card (@sd_card::Card@) admits in 1024-sector units from 2 to 32 GiB and the host reports in CSD version 2's
-- @C_SIZE@. The bridge's sparse load counts the image's nonzero sectors against the host's sparse bound
-- (@max_dirty_sectors@, at most 65536), so an image holding more than the document's bound is refused here.
withCard :: CardGeometry -> Value -> Either String Value
withCard (CardGeometry sectors nonzero) document
  | sectors `mod` 1024 /= 0 || sectors < 0x400000 || sectors > 0x4000000 = Left "an SDHC card is 2..32 GiB in 1024-sector units"
  | otherwise = editNode document
  where
    editNode (Object fields) = do
      devices <- objectField "devices" fields
      nodes <- arrayField "nodes" devices
      index <- case [i | (i, Object node) <- zip [0 ..] (V.toList nodes), KM.lookup "name" node == Just (String "sd")] of
        [single] -> Right single
        _ -> Left "run document needs exactly one sd node"
      node <- asObject (nodes V.! index)
      model <- objectField "model" node
      adapter <- objectField "adapter" model
      options <- objectField "options" adapter
      bound <- case KM.lookup "max_dirty_sectors" options of
        Just (Number value) | Just whole <- toBoundedInteger value -> Right (toInteger (whole :: Int))
        _ -> Left "sd host options lack max_dirty_sectors"
      if nonzero <= bound then Right () else Left "the card image's nonzero sectors exceed the sd host's sparse bound"
      let options' = KM.insert "sectors" (Number (fromInteger sectors)) options
          node' = KM.insert "model" (Object (KM.insert "adapter" (Object (KM.insert "options" (Object options') adapter)) model)) node
      Right (Object (KM.insert "devices" (Object (KM.insert "nodes" (Array (nodes V.// [(index, Object node')])) devices)) fields))
    editNode _ = Left "run document is not an object"
    asObject (Object value) = Right value
    asObject _ = Left "run document entry is not an object"
    objectField key value = maybe (Left ("run document lacks " ++ show key)) asObject (KM.lookup key value)
    arrayField key value = case KM.lookup key value of
      Just (Array items) -> Right items
      _ -> Left ("run document lacks array " ++ show key)
