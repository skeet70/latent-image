{-# LANGUAGE OverloadedStrings #-}
-- | C1's body-state scenario against the canonical FujiMod X-M1 run document.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value (..), eitherDecodeFileStrict)
import qualified Data.Aeson.KeyMap as KM
import Data.Either (isLeft)
import qualified Data.Vector as V
import Data.Word (Word8)
import Emulation.BodyScenario
import Emulation.LensDetect (lensDetectDeasserted)
import System.Environment (getArgs)
import System.Exit (die, exitFailure)

-- | serial_spi1's clocked register endpoint: its registers and clock counter, by an independent traversal.
endpoint :: Value -> Maybe ([(Int, Int)], Int)
endpoint (Object document) = do
  Object devices <- KM.lookup "devices" document
  Array nodes <- KM.lookup "nodes" devices
  [node] <- Just [node | Object node <- V.toList nodes, KM.lookup "name" node == Just (String "serial_spi1")]
  Object model <- KM.lookup "model" node
  Array routes <- KM.lookup "routes" model
  [options] <- Just [options | Object route <- V.toList routes, Just (Object end) <- [KM.lookup "endpoint" route]
                             , Just (Object options) <- [KM.lookup "options" end], Just (Object _) <- [KM.lookup "clock" options]]
  Array items <- KM.lookup "registers" options
  Object clock <- KM.lookup "clock" options
  Number seconds <- KM.lookup "initial_seconds" clock
  pairs <- traverse pair (V.toList items)
  Just (pairs, truncate seconds)
  where
    pair (Array entry) | [Number register, Number value] <- V.toList entry = Just (truncate register, truncate value)
    pair _ = Nothing
endpoint _ = Nothing

-- | The sd node's declared capacity and sparse-allocation bound.
sdCard :: Value -> Maybe (Int, Int)
sdCard (Object document) = do
  Object devices <- KM.lookup "devices" document
  Array nodes <- KM.lookup "nodes" devices
  [node] <- Just [node | Object node <- V.toList nodes, KM.lookup "name" node == Just (String "sd")]
  Object model <- KM.lookup "model" node
  Object adapter <- KM.lookup "adapter" model
  Object options <- KM.lookup "options" adapter
  Number sectors <- KM.lookup "sectors" options
  Number bound <- KM.lookup "max_dirty_sectors" options
  Just (truncate sectors, truncate bound)
sdCard _ = Nothing

expect :: String -> Bool -> IO Bool
expect name ok = putStrLn ((if ok then "ok   " else "FAIL ") ++ name) >> pure ok

-- | Stock's default header (@0x7cb7f4@ with the run document's values), valid but with the date-set flag clear.
defaultHeader :: [Word8]
defaultHeader = [0x00, 0x00, 0x00, 0x00, 0xd0, 0x07, 0x00, 0xff, 0x00, 0x80, 0x00, 0x04, 0x00, 0x00, 0xaa, 0xfc]

main :: IO ()
main = do
  path <- getArgs >>= \arguments -> case arguments of
    [single] -> pure single
    _ -> die "usage: body-scenario-tests RUN_DOCUMENT"
  canonical <- either die pure =<< eitherDecodeFileStrict path
  (declared, _) <- maybe (die "the run document lacks serial_spi1's clocked endpoint") pure (endpoint canonical)
  let made = [0x00, 0x00, 0x64, 0x00, 0xd0, 0x07, 0x00, 0xff, 0x00, 0x80, 0x00, 0x07, 0x00, 0x00, 0xaa, 0x95]
      withHeader header = [(a, if a >= 0x50 && a <= 0x5f then header !! (a - 0x50) else fromIntegral v) | (a, v) <- declared]
      exported = Backup (withHeader made) 845000000
      expected header = [(a, if a == 0x60 then fromIntegral bodyBBootStatus else fromIntegral v) | (a, v) <- withHeader header]
  results <- case (c1BodyRunDocument BodyBHeader exported canonical, c1BodyRunDocument StockMadeHeader exported canonical) of
    (Right scenario, Right control) -> sequence
      [ expect "the scenario carries body B's header over the exported registers, with body B's boot status at 0x60"
          (fmap fst (endpoint scenario) == Just (expected bodyBHeader))
      , expect "the control carries the exported header" (fmap fst (endpoint control) == Just (expected made))
      , expect "the clock starts at the exported counter" (fmap snd (endpoint scenario) == Just 845000000)
      , expect "the lens-detect input is deasserted" (isLeft (lensDetectDeasserted scenario))
      , expect "a backup missing a declared register is refused"
          (isLeft (c1BodyRunDocument BodyBHeader exported {backupRegisters = drop 1 (backupRegisters exported)} canonical))
      , expect "an invalid exported header is refused for the control"
          (isLeft (c1BodyRunDocument StockMadeHeader exported {backupRegisters = [(a, if a == 0x5f then 0 else v) | (a, v) <- backupRegisters exported]} canonical))
      , expect "a counter calendar_validate_fields would reset (year 51) is refused"
          (isLeft (c1BodyRunDocument BodyBHeader exported {backupSeconds = 1609459200} canonical))
      , expect "the canonical clock counter is year 26 and stock's default date counter year 13"
          (clockYear 845000000 == 26 && clockYear 0x1874e380 == 13)
      , expect "body B's header has the date-set flag; stock's default header does not"
          (dateSet bodyBHeader && headerValid defaultHeader && not (dateSet defaultHeader))
      , let pulled = exported {backupRegisters = [(a, if a == 0x60 then 0x07 else if a == 0x5f then 0 else v) | (a, v) <- backupRegisters exported], backupSeconds = 845000123}
        in expect "a continuation carries every register as exported, boot status and an invalid header included, and the counter"
          (fmap endpoint (carriedRunDocument pulled scenario)
            == Right (Just ([(a, fromIntegral v) | (a, v) <- backupRegisters pulled], 845000123)))
      , let poweredOff = exported {backupRegisters = [(a, if a == 0x60 then 0x13 else if a == 0x56 then 0 else v) | (a, v) <- backupRegisters exported], backupSeconds = 845000456}
        in expect "a continuation after POWER OFF carries every register as exported but boot status, which reads the given value"
          (fmap endpoint (carriedWithBootStatus bodyBBootStatus poweredOff scenario)
            == Right (Just ([(a, if a == 0x60 then fromIntegral bodyBBootStatus else fromIntegral v) | (a, v) <- backupRegisters poweredOff], 845000456)))
      , let bound = maybe (-1) snd (sdCard canonical)
        in expect "the reader card (15,126,528 sectors, past 4 GiB) is declared whole with the document's sparse bound"
          (fmap sdCard (withCard (CardGeometry 15126528 50598) scenario) == Right (Just (15126528, bound)))
      , let bound = maybe 0 (toInteger . snd) (sdCard canonical)
        in expect "a card outside SDHC's 1024-sector units or 2..32 GiB, or holding more nonzero sectors than the sparse bound, is refused"
          (all (isLeft . flip withCard scenario) [CardGeometry 15126529 0, CardGeometry 0x3ffc00 0, CardGeometry 0x4000400 0, CardGeometry 15126528 (bound + 1)])
      ]
    (Left problem, _) -> (: []) <$> expect ("the scenario applies: " ++ problem) False
    (_, Left problem) -> (: []) <$> expect ("the control applies: " ++ problem) False
  unless (and results) exitFailure
