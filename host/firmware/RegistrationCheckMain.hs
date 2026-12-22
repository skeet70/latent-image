{-# LANGUAGE OverloadedStrings #-}
-- | registration-check roots RANGES SYMBOLS COMPOSITION
--   registration-check compare RANGES SYMBOLS COMPOSITION REGISTRATIONS_JSON...
-- COMPOSITION: "UNIT LIST_FILE" lines naming each owned unit's registration list. `roots` prints one walker root
-- ("NAME ADDRESS") per listed registration and the sites lines that hand list targets to the nest walk; `compare`
-- prints each listed and each observed owned registration and exits 1 when the sets differ in either direction.
module Main (main) where

import Control.Monad (forM, forM_, unless)
import qualified Data.Aeson as J
import qualified Data.Aeson.Types as J
import qualified Data.Map.Strict as M
import Data.List (nub)
import Data.Word (Word32)
import Numeric (showHex)
import Registrations
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

orFail :: Either String a -> IO a
orFail = either (\message -> hPutStrLn stderr message >> exitFailure) pure

owner :: Owner -> String
owner (Unit unit) = unit
owner Stock = "stock"

parseObserved :: J.Value -> J.Parser [Observed]
parseObserved = J.withArray "registrations" $ mapM row . foldr (:) []
  where
    row = J.withObject "registration" $ \o -> do
      api <- o J..: "api" >>= maybe (fail "unknown api") pure . parseApi
      Observed api <$> o J..: "target" <*> o J..: "registrant" <*> o J..: "count"

load :: FilePath -> FilePath -> FilePath -> IO (Ranges, Symbols, [(Listed, Registration)])
load rangesPath symbolsPath compositionPath = do
  ranges <- readFile rangesPath >>= orFail . parseRanges
  symbols <- readFile symbolsPath >>= orFail . parseSymbols
  units <- map words . lines <$> readFile compositionPath
  listed <- fmap concat $ forM [(unit, path) | [unit, path] <- units] $ \(unit, path) -> readFile path >>= orFail . parseList unit
  resolved <- orFail (mapM (\row -> (,) row <$> resolve symbols row) listed)
  pure (ranges, symbols, resolved)

symbolAt :: Symbols -> Word32 -> String
symbolAt symbols address = case [unit ++ ":" ++ name | (name, rows) <- M.toList symbols, (unit, a) <- rows, a == address] of
  name : _ -> name
  [] -> "-"

main :: IO ()
main = getArgs >>= \args -> case args of
  ["roots", rangesPath, symbolsPath, compositionPath] -> do
    (_, symbols, resolved) <- load rangesPath symbolsPath compositionPath
    let targets = nub [registrationTarget r | (_, r) <- resolved]
        of' apis = nub [hex (registrationTarget r) | (_, r) <- resolved, registrationApi r `elem` apis]
    forM_ targets $ \target -> putStrLn ("root_" ++ map (\c -> if c == ':' then '_' else c) (symbolAt symbols target) ++ "_" ++ drop 2 (hex target) ++ " " ++ hex target)
    unless (null (of' [DispatchRegisterCallback])) $ putStrLn (unwords ("site 0x723390" : of' [DispatchRegisterCallback]))
    unless (null (of' [TimerInsertA])) $ putStrLn (unwords ("timer-callbacks-a" : of' [TimerInsertA]))
    unless (null (of' [TimerInsertB])) $ putStrLn (unwords ("timer-callbacks-b" : of' [TimerInsertB]))
  "compare" : rangesPath : symbolsPath : compositionPath : observedPaths@(_ : _) -> do
    (ranges, symbols, resolved) <- load rangesPath symbolsPath compositionPath
    observedRows <- fmap concat $ forM observedPaths $ \path ->
      J.eitherDecodeFileStrict' path >>= orFail >>= orFail . J.parseEither parseObserved
    let observed = observedRegistrations ranges observedRows
        describe r = unwords [apiName (registrationApi r), hex (registrationTarget r), symbolAt symbols (registrationTarget r), owner (registrationOwner r)]
    forM_ resolved $ \(row, r) -> putStrLn (unwords ["listed", listedUnit row, describe r, show (listedContext row)])
    forM_ (M.toList observed) $ \(r, count) -> putStrLn (unwords ["observed", describe r, show count])
    let found = differences [(r, listedUnit row) | (row, r) <- resolved] observed
    forM_ found $ \difference -> putStrLn $ case difference of
      Unobserved r units -> unwords ("unobserved" : describe r : units)
      Unlisted r count -> unwords ["unlisted", describe r, show count]
    putStrLn ("differences " ++ show (length found))
    unless (null found) exitFailure
  _ -> hPutStrLn stderr "usage: registration-check roots RANGES SYMBOLS COMPOSITION | compare RANGES SYMBOLS COMPOSITION REGISTRATIONS_JSON..." >> exitFailure
