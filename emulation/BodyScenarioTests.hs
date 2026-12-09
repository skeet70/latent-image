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
  let header = bodyBHeader
      exported = Backup [(a, if a >= 0x50 && a <= 0x5f then header !! (a - 0x50) else fromIntegral v) | (a, v) <- declared] 845000000
      expected = [(a, if a == 0x60 then fromIntegral bodyBBootStatus else fromIntegral v) | (a, v) <- backupRegisters exported]
  results <- case (c1BodyRunDocument exported canonical, lensDetectDeasserted canonical) of
    (Right scenario, Right _) -> sequence
      [ expect "the endpoint carries every exported register, with body B's boot status at 0x60"
          (fmap fst (endpoint scenario) == Just expected)
      , expect "the clock starts at the exported counter" (fmap snd (endpoint scenario) == Just 845000000)
      , expect "the lens-detect input is deasserted" (isLeft (lensDetectDeasserted scenario))
      , expect "a backup missing a declared register is refused"
          (isLeft (c1BodyRunDocument exported {backupRegisters = drop 1 (backupRegisters exported)} canonical))
      , expect "an invalid header is refused"
          (isLeft (c1BodyRunDocument exported {backupRegisters = [(a, if a == 0x5f then 0 else v) | (a, v) <- backupRegisters exported]} canonical))
      , expect "a counter calendar_validate_fields would reset (year 51) is refused"
          (isLeft (c1BodyRunDocument exported {backupSeconds = 1609459200} canonical))
      , expect "the canonical clock counter is year 26 and stock's default date counter year 13"
          (clockYear 845000000 == 26 && clockYear 0x1874e380 == 13)
      , expect "body B's header has the date-set flag; stock's default header does not"
          (dateSet bodyBHeader && headerValid defaultHeader && not (dateSet defaultHeader))
      , let pulled = exported {backupRegisters = [(a, if a == 0x60 then 0x07 else if a == 0x5f then 0 else v) | (a, v) <- backupRegisters exported], backupSeconds = 845000123}
        in expect "a continuation carries every register as exported, boot status and an invalid header included, and the counter"
          (fmap endpoint (carriedRunDocument pulled scenario)
            == Right (Just ([(a, fromIntegral v) | (a, v) <- backupRegisters pulled], 845000123)))
      ]
    (Left problem, _) -> (: []) <$> expect ("the scenario applies: " ++ problem) False
    (_, Left problem) -> (: []) <$> expect ("the lens input applies: " ++ problem) False
  unless (and results) exitFailure
